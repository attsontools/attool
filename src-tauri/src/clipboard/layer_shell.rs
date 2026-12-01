use tauri::AppHandle;

pub(crate) fn configure_capture_overlay(app: &AppHandle) -> Result<bool, String> {
    crate::plugin::auxiliary_platform::linux::configure_overlay(app, "capture-overlay")
}
pub(crate) fn capture_overlay_is_layer_shell() -> bool {
    crate::plugin::auxiliary_platform::linux::is_layer_shell("capture-overlay")
}
pub(crate) fn set_capture_overlay_input_region(
    app: &AppHandle,
    region: Option<(i32, i32, i32, i32)>,
) -> Result<(), String> {
    crate::plugin::auxiliary_platform::linux::set_input_region(app, "capture-overlay", region)
}
