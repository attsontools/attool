#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(target_os = "linux"))]
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::Duration,
};
use tauri::{AppHandle, Manager, WebviewWindow};

#[cfg(any(not(target_os = "linux"), test))]
#[derive(Clone, Copy, Debug)]
struct PhysicalInputRegion {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[cfg(any(not(target_os = "linux"), test))]
impl PhysicalInputRegion {
    fn contains(self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

#[cfg(not(target_os = "linux"))]
static INPUT_GENERATIONS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();

#[cfg(not(target_os = "linux"))]
fn next_input_generation(states: &mut HashMap<String, u64>, label: &str) -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let generation = NEXT.fetch_add(1, Ordering::Relaxed);
    states.insert(label.to_string(), generation);
    generation
}

#[cfg(target_os = "linux")]
fn on_main<T: Send + 'static>(
    app: &AppHandle,
    action: impl FnOnce(AppHandle) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = sender.send(action(handle));
    })
    .map_err(|_| "Cannot dispatch auxiliary platform operation")?;
    receiver
        .recv()
        .map_err(|_| "Auxiliary platform operation did not complete")?
}

pub(crate) fn set_overlay_level(app: &AppHandle, window: &WebviewWindow) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        return macos::set_overlay_level(app, window);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, window);
        Ok(())
    }
}
pub(crate) fn configure_overlay(app: &AppHandle, label: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let label = label.to_string();
        on_main(app, move |handle| linux::configure_overlay(&handle, &label))?;
    }
    let window = app
        .get_webview_window(label)
        .ok_or("Auxiliary overlay unavailable")?;
    set_overlay_level(app, &window)
}
pub(crate) fn forget(label: &str) {
    #[cfg(target_os = "linux")]
    linux::forget(label);
    #[cfg(not(target_os = "linux"))]
    if let Ok(mut states) = INPUT_GENERATIONS.get_or_init(Default::default).lock() {
        states.remove(label);
    }
}
pub(crate) fn set_input_region(
    app: &AppHandle,
    label: &str,
    region: Option<(i32, i32, i32, i32)>,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let label = label.to_string();
        return on_main(app, move |handle| {
            linux::set_input_region(&handle, &label, region)
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        let window = app
            .get_webview_window(label)
            .ok_or("Auxiliary overlay unavailable")?;
        let generation = {
            let mut states = INPUT_GENERATIONS
                .get_or_init(Default::default)
                .lock()
                .map_err(|_| "Auxiliary input state unavailable")?;
            next_input_generation(&mut states, label)
        };
        let Some((x, y, width, height)) = region else {
            return window
                .set_ignore_cursor_events(false)
                .map_err(|_| "Cannot restore auxiliary input".to_string());
        };
        let origin = window
            .outer_position()
            .map_err(|_| "Cannot inspect auxiliary position")?;
        let scale = window
            .scale_factor()
            .map_err(|_| "Cannot inspect auxiliary scale")?;
        let region = PhysicalInputRegion {
            x: origin.x as f64 + x as f64 * scale,
            y: origin.y as f64 + y as f64 * scale,
            width: width.max(0) as f64 * scale,
            height: height.max(0) as f64 * scale,
        };
        let label = label.to_string();
        std::thread::spawn(move || {
            let mut last_ignore = None;
            loop {
                let Ok(states) = INPUT_GENERATIONS.get_or_init(Default::default).lock() else {
                    return;
                };
                if states.get(&label) != Some(&generation) {
                    return;
                }
                if let Ok(cursor) = window.cursor_position() {
                    let ignore = !region.contains(cursor.x, cursor.y);
                    if last_ignore != Some(ignore) {
                        if window.set_ignore_cursor_events(ignore).is_err() {
                            return;
                        }
                        last_ignore = Some(ignore);
                    }
                }
                drop(states);
                std::thread::sleep(Duration::from_millis(16));
            }
        });
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::PhysicalInputRegion;
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn old_cursor_worker_cannot_resume_when_a_label_is_reused() {
        let mut states = std::collections::HashMap::new();
        let old = super::next_input_generation(&mut states, "overlay");
        states.remove("overlay");
        let new = super::next_input_generation(&mut states, "overlay");
        assert_ne!(old, new);
    }
    #[test]
    fn overlay_input_region_only_contains_its_control_bounds() {
        let region = PhysicalInputRegion {
            x: 100.0,
            y: 200.0,
            width: 240.0,
            height: 56.0,
        };
        assert!(region.contains(100.0, 200.0));
        assert!(region.contains(339.0, 255.0));
        assert!(!region.contains(99.0, 220.0));
        assert!(!region.contains(180.0, 257.0));
    }
}
