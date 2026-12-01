use tauri::{AppHandle, WebviewWindow};

#[cfg(target_os = "macos")]
pub(crate) fn set_overlay_level(app: &AppHandle, overlay: &WebviewWindow) -> Result<(), String> {
    use std::ffi::{c_char, c_void};
    use std::sync::mpsc;

    // Tauri's always-on-top level remains below Dock; overlays must cover system UI.
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGWindowLevelForKey(key: i32) -> i32;
    }
    #[link(name = "objc")]
    unsafe extern "C" {
        fn sel_registerName(name: *const c_char) -> *const c_void;
        fn objc_msgSend();
    }

    const CG_SCREEN_SAVER_WINDOW_LEVEL_KEY: i32 = 13;
    let window = overlay
        .ns_window()
        .map_err(|error| format!("Cannot inspect auxiliary overlay：{error}"))?
        as usize;
    let (sender, receiver) = mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let result = unsafe {
            let selector = sel_registerName(b"setLevel:\0".as_ptr().cast());
            if selector.is_null() {
                Err("读取 macOS 窗口层级接口失败".to_string())
            } else {
                let level = CGWindowLevelForKey(CG_SCREEN_SAVER_WINDOW_LEVEL_KEY) - 1;
                let send: unsafe extern "C" fn(*mut c_void, *const c_void, isize) =
                    std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
                send(window as *mut c_void, selector, level as isize);
                Ok(())
            }
        };
        let _ = sender.send(result);
    })
    .map_err(|error| format!("Cannot set auxiliary overlay level：{error}"))?;
    receiver
        .recv()
        .map_err(|_| "Auxiliary overlay level operation did not complete".to_string())?
}
