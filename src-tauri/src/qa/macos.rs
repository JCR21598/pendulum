//! macOS parts of QA mode: WKWebView snapshots, and keeping an off-screen window drawing.

use super::{Png, QaError};
use block2::RcBlock;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send, sel};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
use objc2_foundation::{NSDictionary, NSError};
use objc2_web_kit::WKWebView;
use std::sync::mpsc;
use std::time::Duration;
use tauri::{WebviewWindow, Wry};

/// Make the QA window invisible without pausing its web view (see `docs/qa/` for the evidence):
///
/// - fully transparent, and clicks pass through it;
/// - on every Space, full-screen ones included, and left alone by Mission Control: a window on a
///   Space that isn't showing isn't on screen, and stops drawing;
/// - WebKit's window occlusion detection off. WebKit stops drawing, and stops the animation frames
///   pdf.js renders with, when it considers the window occluded, and a transparent window is. The
///   switch is private WKWebView API, which is acceptable because only QA builds use it.
///
/// Runs on the main thread after this returns. A WebKit without the switch is logged, and the QA
/// state then reports `rendering: false`.
pub fn make_invisible(window: &WebviewWindow<Wry>) -> Result<(), QaError> {
    window
        .with_webview(|webview| {
            // SAFETY: on macOS `ns_window` and `inner` are the live NSWindow and WKWebView, and
            // this closure runs on the main thread. Private API is only called after checking
            // that the view responds to it.
            let ns_window = unsafe { &*(webview.ns_window() as *const AnyObject) };
            let () = unsafe { msg_send![ns_window, setAlphaValue: 0.0f64] };
            let () = unsafe { msg_send![ns_window, setIgnoresMouseEvents: true] };
            // NSWindowCollectionBehavior: CanJoinAllSpaces | Stationary | IgnoresCycle | FullScreenAuxiliary.
            let behavior: usize = unsafe { msg_send![ns_window, collectionBehavior] };
            let all_spaces: usize = 1 | (1 << 4) | (1 << 6) | (1 << 8);
            let () = unsafe { msg_send![ns_window, setCollectionBehavior: behavior | all_spaces] };
            let view = unsafe { &*(webview.inner() as *const AnyObject) };
            let switch = sel!(_setWindowOcclusionDetectionEnabled:);
            let available: bool = unsafe { msg_send![view, respondsToSelector: switch] };
            if available {
                let () = unsafe { msg_send![view, _setWindowOcclusionDetectionEnabled: false] };
            } else {
                eprintln!("pendulum QA: this WebKit can't ignore window occlusion; the invisible window may not draw");
            }
        })
        .map_err(|e| QaError::new("io", e.to_string()))
}

/// Quit as the Quit menu item does. Must run on the main thread.
pub fn quit() {
    // SAFETY: `terminate:` takes any sender, `nil` included, and this is the main thread.
    unsafe {
        let application: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let () = msg_send![application, terminate: std::ptr::null::<AnyObject>()];
    }
}

/// A PNG of what the web view shows, at the display's pixel density.
pub fn snapshot(window: &WebviewWindow<Wry>, timeout: Duration) -> Result<Png, QaError> {
    let (sender, receiver) = mpsc::channel::<Result<Png, String>>();
    window
        .with_webview(move |webview| {
            // SAFETY: on macOS `inner` is the window's live WKWebView, and this runs on the main
            // thread, where WebKit must be called.
            let view = unsafe { &*(webview.inner() as *const WKWebView) };
            let handler = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
                // SAFETY: WebKit passes either an image or an error, each valid for this call.
                let result = match unsafe { (image.as_ref(), error.as_ref()) } {
                    (Some(image), _) => encode_png(image),
                    (None, Some(error)) => Err(error.localizedDescription().to_string()),
                    (None, None) => Err("WebKit returned no image".into()),
                };
                let _ = sender.send(result);
            });
            // SAFETY: a nil configuration snapshots the visible bounds.
            unsafe { view.takeSnapshotWithConfiguration_completionHandler(None, &handler) };
        })
        .map_err(|e| QaError::new("io", e.to_string()))?;
    match receiver.recv_timeout(timeout) {
        Ok(Ok(png)) => Ok(png),
        Ok(Err(message)) => Err(QaError::new("io", format!("the snapshot failed: {message}"))),
        Err(_) => Err(super::paused(timeout)),
    }
}

fn encode_png(image: &NSImage) -> Result<Png, String> {
    let tiff = image.TIFFRepresentation().ok_or("the snapshot has no bitmap")?;
    let bitmap = NSBitmapImageRep::imageRepWithData(&tiff).ok_or("the snapshot's bitmap could not be read")?;
    // SAFETY: an empty properties dictionary is valid for every file type.
    let png = unsafe { bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }
        .ok_or("the snapshot could not be encoded as PNG")?;
    Ok(Png { bytes: png.to_vec(), width: bitmap.pixelsWide() as u32, height: bitmap.pixelsHigh() as u32 })
}
