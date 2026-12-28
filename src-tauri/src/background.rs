//! Windows for automated runs (QA mode, `npm run smoke` and `npm run measure`), which must keep
//! drawing without getting in the way of whoever is using the computer. Public API only: release
//! builds include this. See `docs/qa/` for the evidence. Linux has no window that does this: there the
//! scripts give the app a virtual display of its own (`scripts/virtual-display.mjs`).

use tauri::{Runtime, WebviewWindowBuilder};

/// Invisible to people, but not fully transparent: WebKit can take such a window for a covered one,
/// and stop drawing.
#[cfg(target_os = "macos")]
const ALPHA: f64 = 0.01;

/// Keep WebView2 drawing in a window nobody can see (`CalculateNativeWinOcclusion` is what stops it).
/// The rest is what wry passes by default, which these replace.
#[cfg(windows)]
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,CalculateNativeWinOcclusion";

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

/// Settings for a window that [`hide`] then finishes. Never focused.
fn unobtrusive<'a, R: Runtime, M: tauri::Manager<R>>(
    window: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    window
        .decorations(false)
        .focused(false)
        .skip_taskbar(true)
        .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
}

/// Place a window that [`hide`] then makes invisible: borderless, because macOS keeps a titled
/// window's title bar on screen, with one point of it over the main display, because a window on no
/// display stops drawing.
#[cfg(target_os = "macos")]
pub fn place<'a, R: Runtime, M: tauri::Manager<R>>(
    window: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    unobtrusive(window).position(1.0 - crate::WINDOW_SIZE.0, 100.0).always_on_top(true).visible_on_all_workspaces(true)
}

/// Prepare a window that [`hide`] then puts beyond every display. It starts hidden: Tauri ignores a
/// starting position on no display, and would show the window on the main one. It can't be focused.
#[cfg(windows)]
pub fn place<'a, R: Runtime, M: tauri::Manager<R>>(
    window: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    unobtrusive(window).visible(false).focusable(false).additional_browser_args(BROWSER_ARGS)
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

/// Show a placed window beyond every display, without activating it. It stays out of Alt+Tab and the
/// taskbar, and is on every virtual desktop: Windows treats a window on another one as hidden. Fails if
/// the window is on a display after all.
#[cfg(windows)]
pub fn hide<R: Runtime>(window: &tauri::WebviewWindow<R>) -> tauri::Result<()> {
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowLongPtrW,
        SetWindowPos, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    };

    /// Far from any display, and still a coordinate every part of Windows can handle (16 bits).
    const BEYOND: i32 = -30_000;
    let hwnd = window.hwnd()?.0;
    // SAFETY: `hwnd` is the live window, and these only read and set its style, place and visibility.
    let on_display = unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (style & !(WS_EX_APPWINDOW as isize)) | WS_EX_TOOLWINDOW as isize);
        // Not Tauri's `show`, which activates the window.
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        SetWindowPos(hwnd, std::ptr::null_mut(), BEYOND, BEYOND, 0, 0, flags);
        !MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL).is_null()
    };
    if on_display {
        return Err(std::io::Error::other("the window of this automated run is still on a display").into());
    }
    Ok(())
}
