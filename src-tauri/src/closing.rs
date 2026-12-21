//! Asking the UI before the app closes, so a quit or a closed window never drops unsaved changes.
//!
//! Only the UI knows what is unsaved. When the user quits or closes the window, the host keeps the
//! app open and sends the page a `pendulum:close-requested` event; the UI answers with `app.close`
//! requests ([`CloseStep`]), and `confirm` closes the app. Until the UI says it is listening, there
//! is nothing to lose and the app closes right away. A page that doesn't react at all can't keep the
//! app open for good: after [`GRACE`] a native dialog offers to close it anyway. Choosing to wait
//! leaves the request standing, so a page that comes back late can still ask and close the app.
//!
//! The host's own exits (measurement runs, `qa:stop`) call `AppHandle::exit`, which doesn't ask.

use pendulum_core::contract::CloseStep;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Manager, Runtime, WindowEvent};

/// How long the UI may take to react to a close request before the user is offered a way out.
const GRACE: Duration = Duration::from_secs(5);

const ASK_SCRIPT: &str = "window.dispatchEvent(new Event('pendulum:close-requested'));";

/// Where the exchange with the UI stands.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    /// The UI hasn't loaded, so nothing can be unsaved.
    #[default]
    NotListening,
    Listening,
    /// Asked, with no reaction yet. The number tells this request from later ones.
    Asked(u64),
    /// Asked, and the user chose to wait for the UI. It may still react, but another request asks
    /// again.
    Waiting,
    /// The UI is dealing with the request: saving, or waiting for the user to choose.
    Deciding,
}

/// What to do about a request to close.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Close,
    /// Stay open and send the UI this request.
    Ask(u64),
    /// Stay open; the UI has yet to react to an earlier request.
    Wait,
}

/// Decides whether the app may close. One per app, shared by the window, the quit command and the
/// core's `app.close` sink.
#[derive(Debug, Default)]
pub struct CloseGuard {
    /// The state, and the last request's number.
    state: Mutex<(State, u64)>,
}

impl CloseGuard {
    fn state(&self) -> MutexGuard<'_, (State, u64)> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn request(&self) -> Verdict {
        let mut guard = self.state();
        match guard.0 {
            State::NotListening => Verdict::Close,
            State::Asked(_) => Verdict::Wait,
            // Deciding too: the last request may have been cancelled, which the UI doesn't report.
            State::Listening | State::Waiting | State::Deciding => {
                guard.1 += 1;
                guard.0 = State::Asked(guard.1);
                Verdict::Ask(guard.1)
            }
        }
    }

    /// Take in the UI's answer. Returns whether to close now, which only a request can lead to.
    fn answer(&self, step: CloseStep) -> bool {
        let mut guard = self.state();
        match step {
            CloseStep::Ready => guard.0 = State::Listening,
            CloseStep::Received if matches!(guard.0, State::Asked(_) | State::Waiting) => guard.0 = State::Deciding,
            CloseStep::Received => {}
            CloseStep::Confirm => return matches!(guard.0, State::Asked(_) | State::Waiting | State::Deciding),
        }
        false
    }

    /// Whether the UI has yet to react to this request.
    fn unanswered(&self, request: u64) -> bool {
        self.state().0 == State::Asked(request)
    }

    /// The user chose to wait for the UI to react to this request.
    fn wait(&self, request: u64) {
        let mut guard = self.state();
        if guard.0 == State::Asked(request) {
            guard.0 = State::Waiting;
        }
    }

    /// The core's sink for `app.close`.
    pub fn sink<R: Runtime>(self: &Arc<Self>, app: AppHandle<R>) -> pendulum_core::dispatch::CloseSink {
        let guard = Arc::clone(self);
        Box::new(move |step| {
            if guard.answer(step) {
                app.exit(0);
            }
        })
    }

    /// The user asked to close the app: whether it may close now. If not, the UI has been asked.
    pub fn may_close<R: Runtime>(self: &Arc<Self>, app: &AppHandle<R>) -> bool {
        match self.request() {
            Verdict::Close => true,
            Verdict::Wait => false,
            Verdict::Ask(request) => {
                let (guard, app) = (Arc::clone(self), app.clone());
                std::thread::spawn(move || guard.ask(request, app));
                false
            }
        }
    }

    fn ask<R: Runtime>(self: Arc<Self>, request: u64, app: AppHandle<R>) {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.eval(ASK_SCRIPT);
        }
        std::thread::sleep(GRACE);
        if !self.unanswered(request) {
            return;
        }
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            // The UI may have reacted before the main thread got to this.
            if !self.unanswered(request) {
                return;
            }
            // And it may react while the dialog is up: then it decides, not this dialog.
            if close_unresponsive(&handle) && self.unanswered(request) {
                handle.exit(0);
            }
            self.wait(request);
        });
    }

    /// Ask before the main window closes.
    pub fn attach<R: Runtime>(self: &Arc<Self>, builder: tauri::Builder<R>) -> tauri::Builder<R> {
        let guard = Arc::clone(self);
        builder.on_window_event(move |window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && !guard.may_close(window.app_handle())
            {
                api.prevent_close();
            }
        })
    }
}

/// Offer to close an app whose page doesn't react. Runs on the main thread, as macOS requires.
fn close_unresponsive<R: Runtime>(app: &AppHandle<R>) -> bool {
    let mut dialog = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("Pendulum isn't responding")
        .set_description("Close it anyway? Changes that haven't been saved will be lost. Choose No to keep waiting.")
        .set_buttons(rfd::MessageButtons::YesNo);
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.set_parent(&window);
    }
    dialog.show() == rfd::MessageDialogResult::Yes
}

/// Ask before macOS quits the app: Cmd+Q, Quit in the menu bar or the Dock, and logging out all
/// send the application `terminate:`, which goes past Tauri's exit events. AppKit first asks the
/// application delegate whether to go on; Tauri's delegate has no answer, so this adds one.
#[cfg(target_os = "macos")]
pub mod quit {
    use super::CloseGuard;
    use objc2::ffi::class_addMethod;
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{class, msg_send, sel};
    use std::sync::{Arc, OnceLock};
    use tauri::{AppHandle, Runtime};

    static MAY_QUIT: OnceLock<Box<dyn Fn() -> bool + Send + Sync>> = OnceLock::new();

    // `NSApplicationTerminateReply`.
    const TERMINATE_CANCEL: usize = 0;
    const TERMINATE_NOW: usize = 1;

    extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _sender: *mut AnyObject) -> usize {
        if MAY_QUIT.get().is_none_or(|may_quit| may_quit()) { TERMINATE_NOW } else { TERMINATE_CANCEL }
    }

    /// Call on the main thread once the app is running, when its delegate is in place.
    pub fn attach<R: Runtime>(guard: &Arc<CloseGuard>, app: &AppHandle<R>) {
        let (guard, app) = (Arc::clone(guard), app.clone());
        if MAY_QUIT.set(Box::new(move || guard.may_close(&app))).is_err() {
            return;
        }
        // SAFETY: `should_terminate` has the signature AppKit declares for the method
        // (`- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)sender`),
        // which the encoding spells out: NSUInteger, self, _cmd, object. The delegate and its class
        // are live, and this runs on the main thread, the only one AppKit calls the method on.
        let added = unsafe {
            let application: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let delegate: *mut AnyObject = msg_send![application, delegate];
            delegate.as_ref().is_some_and(|delegate| {
                let imp: extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize = should_terminate;
                let class: *const AnyClass = delegate.class();
                class_addMethod(
                    class.cast_mut(),
                    sel!(applicationShouldTerminate:),
                    std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize, Imp>(imp),
                    c"Q@:@".as_ptr(),
                )
                .as_bool()
            })
        };
        if !added {
            // Tauri's delegate answers by itself now: this module needs another look.
            eprintln!("pendulum: quitting can't ask about unsaved changes on this system");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closes_right_away_until_the_ui_listens() {
        let guard = CloseGuard::default();
        assert_eq!(guard.request(), Verdict::Close);
        assert!(!guard.answer(CloseStep::Ready));
        assert_eq!(guard.request(), Verdict::Ask(1));
    }

    #[test]
    fn closes_only_when_the_ui_confirms_a_request() {
        let guard = CloseGuard::default();
        guard.answer(CloseStep::Ready);
        assert!(!guard.answer(CloseStep::Confirm), "nobody asked to close");
        guard.request();
        assert!(!guard.answer(CloseStep::Received));
        assert!(guard.answer(CloseStep::Confirm));
    }

    #[test]
    fn asks_again_after_a_cancel_but_not_while_the_ui_has_yet_to_react() {
        let guard = CloseGuard::default();
        guard.answer(CloseStep::Ready);
        assert_eq!(guard.request(), Verdict::Ask(1));
        assert_eq!(guard.request(), Verdict::Wait);
        guard.answer(CloseStep::Received);
        // The user cancelled, which the UI doesn't report, and quits again.
        assert_eq!(guard.request(), Verdict::Ask(2));
    }

    #[test]
    fn only_a_request_the_ui_never_reacted_to_counts_as_unanswered() {
        let guard = CloseGuard::default();
        guard.answer(CloseStep::Ready);
        guard.request();
        assert!(guard.unanswered(1));
        guard.wait(1);
        assert!(!guard.unanswered(1));
        assert_eq!(guard.request(), Verdict::Ask(2));
        assert!(!guard.unanswered(1), "an old request's timer says nothing about the new one");
        guard.answer(CloseStep::Received);
        assert!(!guard.unanswered(2), "the user may take as long as they like to decide");
    }

    #[test]
    fn a_ui_that_reacts_after_the_user_chose_to_wait_can_still_close_the_app() {
        let guard = CloseGuard::default();
        guard.answer(CloseStep::Ready);
        guard.request();
        guard.wait(1);
        assert!(!guard.answer(CloseStep::Received));
        assert!(guard.answer(CloseStep::Confirm));
    }
}
