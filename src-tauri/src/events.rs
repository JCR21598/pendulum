//! Handing the core's [`SessionEvent`]s to the page, as DOM events like the close request (see
//! [`crate::closing`]). Tauri's own events would need the webview to have more than `core_call`.
//! The page's end is `onEvent` in `src/platform/tauri.ts`.

use pendulum_core::contract::SessionEvent;
use pendulum_core::session::EventSink;
use tauri::{AppHandle, Manager, Runtime};

fn script(event: &SessionEvent) -> serde_json::Result<String> {
    let json = serde_json::to_string(event)?; // JSON is also a JavaScript expression
    Ok(format!("window.dispatchEvent(new CustomEvent('pendulum:session-event', {{ detail: {json} }}));"))
}

/// The core's sink for events. They reach the page in the order they were sent.
pub fn sink<R: Runtime>(app: AppHandle<R>) -> EventSink {
    Box::new(move |event| {
        // Without a window there is nobody to tell.
        if let (Some(window), Ok(script)) = (app.get_webview_window("main"), script(event)) {
            let _ = window.eval(script);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pendulum_core::contract::ProjectEvent;
    use pendulum_core::error::{CoreError, ErrorCode};

    #[test]
    fn text_in_an_event_stays_text() {
        let message = "it's \"broken\" }); alert(1); //\u{2028}";
        let event = ProjectEvent::ToolchainFailed(CoreError::new(ErrorCode::Io, message));
        let script = script(&SessionEvent { session: 3, task: 5, event }).unwrap();
        let json = script
            .strip_prefix("window.dispatchEvent(new CustomEvent('pendulum:session-event', { detail: ")
            .and_then(|rest| rest.strip_suffix(" }));"))
            .unwrap();
        let detail: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(detail["session"], 3);
        assert_eq!(detail["task"], 5);
        assert_eq!(detail["event"]["kind"], "toolchain.failed");
        assert_eq!(detail["event"]["data"]["message"], message);
    }
}
