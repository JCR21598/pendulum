//! Windows for automated runs (QA mode, `npm run smoke` and `npm run measure`), which must keep
//! drawing without getting in the way of whoever is using the computer. Public API only: release
//! builds include this. See `docs/qa/` for the macOS evidence.

use tauri::{Runtime, WebviewWindowBuilder};

/// The main window's size, as `lib.rs` builds it.
pub const SIZE: (f64, f64) = (1280.0, 800.0);

/// Invisible to people, but not fully transparent: WebKit can take such a window for a covered one,
/// and stop drawing.
#[cfg(target_os = "macos")]
const ALPHA: f64 = 0.01;

/// Launch without a Dock icon or menu bar, out of the app switcher, and without taking focus from
/// the app in use. Call it on the main thread, after Tauri has built the app (it must be the one to
/// create the `NSApplication`, which it subclasses) and before the app runs.
#[cfg(target_os = "macos")]
pub fn launch_in_background(app: &mut tauri::App) {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    // Tauri applies its policy only once the app has launched. macOS brings an app bundle to the
    // front before that, unless it already has this policy.
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    /// `NSApplicationActivationPolicyAccessory`.
    const ACCESSORY: isize = 1;
    // SAFETY: `setActivationPolicy:` takes any policy, and this is the main thread.
    unsafe {
        let application: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: bool = msg_send![application, setActivationPolicy: ACCESSORY];
    }
}

/// Place a window that [`hide`] then makes invisible: borderless, because macOS keeps a titled
/// window's title bar on screen, with one point of it over the main display, because a window on no
/// display stops drawing. Never focused.
pub fn place<'a, R: Runtime, M: tauri::Manager<R>>(
    window: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    window
        .position(1.0 - SIZE.0, 100.0)
        .decorations(false)
        .focused(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
}

/// Make a placed window see-through and click-through, on every Space, full-screen ones included, and
/// left alone by Mission Control: a window on a Space that isn't showing isn't on screen, and stops
/// drawing. Call it on the main thread.
#[cfg(target_os = "macos")]
pub fn hide<R: Runtime>(window: &tauri::WebviewWindow<R>) -> tauri::Result<()> {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;

    window.set_ignore_cursor_events(true)?;
    // SAFETY: `ns_window` is the live NSWindow, and this is the main thread.
    let ns_window = unsafe { &*(window.ns_window()? as *const AnyObject) };
    let () = unsafe { msg_send![ns_window, setAlphaValue: ALPHA] };
    // NSWindowCollectionBehavior: CanJoinAllSpaces | Stationary | IgnoresCycle | FullScreenAuxiliary.
    let behavior: usize = unsafe { msg_send![ns_window, collectionBehavior] };
    let all_spaces: usize = 1 | (1 << 4) | (1 << 6) | (1 << 8);
    let () = unsafe { msg_send![ns_window, setCollectionBehavior: behavior | all_spaces] };
    Ok(())
}
