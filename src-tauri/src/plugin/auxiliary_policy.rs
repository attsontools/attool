use super::{auxiliary_window::AuxiliaryWindowError, package::AuxiliaryWindow};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone)]
pub struct WindowRecord {
    pub instance_id: String,
    pub app_id: String,
    pub window_id: String,
    pub declaration: AuxiliaryWindow,
    pub owner_session: Option<String>,
    pub bounds: Rect,
    pub scale: f64,
}
#[derive(Debug, Clone)]
pub struct FrameBinding {
    pub app_id: String,
    pub label: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameRequest {
    request_id: String,
    app_id: String,
    label: String,
    instance_id: Option<String>,
}
#[derive(Default)]
pub struct WindowPolicy {
    pub windows: BTreeMap<String, WindowRecord>,
    pub sessions: HashMap<String, FrameBinding>,
    frame_requests: HashMap<String, FrameRequest>,
}
pub struct OpenPlan {
    pub label: String,
    pub replace: Vec<String>,
    pub created: bool,
}

impl WindowPolicy {
    pub fn begin_native_frame(
        &mut self,
        app_id: &str,
        label: &str,
        native_instance: Option<&str>,
    ) -> Result<FrameRequest, AuxiliaryWindowError> {
        if label != "main"
            && !self.windows.get(label).is_some_and(|record| {
                record.app_id == app_id && Some(record.instance_id.as_str()) == native_instance
            })
        {
            return Err(denied());
        }
        Ok(self.begin_frame(app_id, label))
    }
    fn begin_frame(&mut self, app_id: &str, label: &str) -> FrameRequest {
        let request = FrameRequest {
            request_id: uuid::Uuid::new_v4().to_string(),
            app_id: app_id.into(),
            label: label.into(),
            instance_id: self
                .windows
                .get(label)
                .map(|record| record.instance_id.clone()),
        };
        self.frame_requests.insert(label.into(), request.clone());
        request
    }

    pub fn bind_requested(
        &mut self,
        request: &FrameRequest,
        session: &str,
        app_id: &str,
        label: &str,
        entry: &str,
        main_entry: &str,
    ) -> Result<Vec<String>, AuxiliaryWindowError> {
        if request.app_id != app_id
            || request.label != label
            || self.frame_requests.get(label) != Some(request)
            || request.instance_id
                != self
                    .windows
                    .get(label)
                    .map(|record| record.instance_id.clone())
        {
            return Err(denied());
        }
        let displaced = self.bind(session, app_id, label, entry, main_entry)?;
        self.frame_requests.remove(label);
        Ok(displaced)
    }
    pub fn instance_for_open(&self, label: &str, native_exists: bool) -> String {
        self.windows
            .get(label)
            .filter(|_| native_exists)
            .map(|record| record.instance_id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
    }
    pub fn plan_open(
        &self,
        app_id: &str,
        window_id: &str,
        declaration: &AuxiliaryWindow,
    ) -> Result<OpenPlan, AuxiliaryWindowError> {
        let stable = super::auxiliary_window::auxiliary_window_label(app_id, window_id);
        let label = if declaration.instance_policy == "multiple" {
            if declaration.presentation != "floatingPin" {
                return Err(denied());
            }
            format!("{stable}-{}", uuid::Uuid::new_v4().simple())
        } else {
            stable
        };
        let replace: Vec<String> = self
            .windows
            .iter()
            .filter(|(existing, record)| {
                record.app_id == app_id
                    && *existing != &label
                    && declaration.presentation == "fullscreenOverlay"
                    && record.declaration.presentation == "fullscreenOverlay"
            })
            .map(|(label, _)| label.clone())
            .collect();
        let created = !self.windows.contains_key(&label);
        let count = self
            .windows
            .values()
            .filter(|record| record.app_id == app_id)
            .count();
        if count - replace.len() + usize::from(created) > 8 {
            return Err(AuxiliaryWindowError::new(
                "HOST_UI_INSTANCE_LIMIT",
                "Application auxiliary window limit reached",
            ));
        }
        Ok(OpenPlan {
            label,
            replace,
            created,
        })
    }
    pub fn bind(
        &mut self,
        session: &str,
        app_id: &str,
        label: &str,
        entry: &str,
        main_entry: &str,
    ) -> Result<Vec<String>, AuxiliaryWindowError> {
        let valid = if label == "main" {
            entry == main_entry
        } else {
            self.windows
                .get(label)
                .is_some_and(|record| record.app_id == app_id && record.declaration.entry == entry)
        };
        if !valid {
            return Err(denied());
        }
        let displaced = self
            .sessions
            .iter()
            .filter(|(_, binding)| binding.label == label)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in &displaced {
            self.sessions.remove(id);
        }
        self.sessions.insert(
            session.into(),
            FrameBinding {
                app_id: app_id.into(),
                label: label.into(),
            },
        );
        Ok(displaced)
    }
    pub fn authorize(
        &self,
        session: &str,
        label: &str,
    ) -> Result<&FrameBinding, AuxiliaryWindowError> {
        self.sessions
            .get(session)
            .filter(|binding| binding.label == label)
            .ok_or_else(denied)
    }
    pub fn control(
        &self,
        session: &str,
        label: &str,
        control: &str,
    ) -> Result<&WindowRecord, AuxiliaryWindowError> {
        let binding = self.authorize(session, label)?;
        let record = self
            .windows
            .get(label)
            .filter(|record| record.app_id == binding.app_id)
            .ok_or_else(denied)?;
        if control == "close"
            || record.declaration.presentation == "floatingPin"
                && matches!(control, "resize" | "drag")
            || record.declaration.presentation == "fullscreenOverlay" && control == "input-region"
            || record.declaration.presentation == "fullscreenOverlay"
                && record.declaration.instance_policy == "single"
                && control == "hide"
        {
            Ok(record)
        } else {
            Err(denied())
        }
    }
    pub fn revoke_app(&mut self, app_id: &str) -> (Vec<String>, Vec<String>) {
        self.frame_requests
            .retain(|_, request| request.app_id != app_id);
        let labels = self
            .windows
            .iter()
            .filter(|(_, record)| record.app_id == app_id)
            .map(|(label, _)| label.clone())
            .collect::<Vec<_>>();
        let sessions = self
            .sessions
            .iter()
            .filter(|(_, binding)| binding.app_id == app_id)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        self.windows.retain(|_, record| record.app_id != app_id);
        self.sessions.retain(|_, binding| binding.app_id != app_id);
        (labels, sessions)
    }
    pub fn owned_by_session(&self, session: &str) -> Vec<String> {
        self.windows
            .iter()
            .filter(|(_, record)| record.owner_session.as_deref() == Some(session))
            .map(|(label, _)| label.clone())
            .collect()
    }
    pub fn remove_window(&mut self, label: &str, instance: Option<&str>) -> Option<Vec<String>> {
        if instance.is_some_and(|expected| {
            self.windows
                .get(label)
                .is_none_or(|record| record.instance_id != expected)
        }) {
            return None;
        }
        self.windows.remove(label);
        self.frame_requests.remove(label);
        let sessions = self
            .sessions
            .iter()
            .filter(|(_, binding)| binding.label == label)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for session in &sessions {
            self.sessions.remove(session);
        }
        Some(sessions)
    }
}
pub fn layout(presentation: &str, bounds: Rect) -> Result<Rect, AuxiliaryWindowError> {
    let (width, height) = match presentation {
        "bottomPanel" => (bounds.width, 260.0_f64.min(bounds.height)),
        "centeredDialog" => (
            (bounds.width * 0.78).max(900.0).min(bounds.width),
            (bounds.height * 0.76).max(620.0).min(bounds.height),
        ),
        "fullscreenOverlay" => (bounds.width, bounds.height),
        "floatingPin" => (600.0_f64.min(bounds.width), 400.0_f64.min(bounds.height)),
        _ => return Err(denied()),
    };
    Ok(Rect {
        x: bounds.x + (bounds.width - width) / 2.0,
        y: if presentation == "bottomPanel" {
            bounds.y + bounds.height - height
        } else {
            bounds.y + (bounds.height - height) / 2.0
        },
        width,
        height,
    })
}
pub fn clamp_size(width: f64, height: f64, bounds: Rect) -> Result<Rect, AuxiliaryWindowError> {
    if ![width, height]
        .iter()
        .all(|value| value.is_finite() && (1.0..=4096.0).contains(value))
    {
        return Err(denied());
    }
    Ok(Rect {
        width: width.min(bounds.width),
        height: height.min(bounds.height),
        ..bounds
    })
}
pub fn clamp_pin(rect: Rect, bounds: Rect) -> Result<Rect, AuxiliaryWindowError> {
    if !rect.x.is_finite() || !rect.y.is_finite() {
        return Err(denied());
    }
    let size = clamp_size(rect.width, rect.height, bounds)?;
    Ok(Rect {
        x: rect.x.clamp(bounds.x, bounds.x + bounds.width - size.width),
        y: rect
            .y
            .clamp(bounds.y, bounds.y + bounds.height - size.height),
        ..size
    })
}

pub fn clamp_rect(rect: Rect, bounds: Rect) -> Result<Rect, AuxiliaryWindowError> {
    if ![rect.x, rect.y, rect.width, rect.height]
        .iter()
        .all(|value| value.is_finite())
        || rect.width < 0.0
        || rect.height < 0.0
    {
        return Err(denied());
    }
    let x = rect.x.clamp(bounds.x, bounds.x + bounds.width);
    let y = rect.y.clamp(bounds.y, bounds.y + bounds.height);
    let right = (rect.x + rect.width).clamp(bounds.x, bounds.x + bounds.width);
    let bottom = (rect.y + rect.height).clamp(bounds.y, bounds.y + bounds.height);
    Ok(Rect {
        x,
        y,
        width: (right - x).max(0.0),
        height: (bottom - y).max(0.0),
    })
}
fn denied() -> AuxiliaryWindowError {
    AuxiliaryWindowError::new(
        "HOST_UI_SESSION_INVALID",
        "Auxiliary session is unavailable",
    )
}

#[derive(Debug, PartialEq)]
pub struct WindowFlags {
    pub transparent: bool,
    pub resizable: bool,
}
pub fn window_flags(presentation: &str) -> WindowFlags {
    let overlay = presentation == "fullscreenOverlay";
    WindowFlags {
        transparent: overlay,
        resizable: !overlay,
    }
}

#[derive(Default)]
pub struct ShutdownPolicy {
    phase: std::sync::atomic::AtomicU8,
}
impl ShutdownPolicy {
    pub fn begin(&self) -> bool {
        self.phase
            .compare_exchange(
                0,
                1,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            )
            .is_ok()
    }
    pub fn complete(&self) {
        self.phase.store(2, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn is_closing(&self) -> bool {
        self.phase.load(std::sync::atomic::Ordering::SeqCst) != 0
    }
    pub fn is_complete(&self) -> bool {
        self.phase.load(std::sync::atomic::Ordering::SeqCst) == 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn declaration(presentation: &str, policy: &str) -> AuxiliaryWindow {
        serde_json::from_value(serde_json::json!({"entry":"ui/window.html", "presentation":presentation, "instancePolicy":policy})).unwrap()
    }
    fn bounds() -> Rect {
        Rect {
            x: -1000.0,
            y: 50.0,
            width: 1000.0,
            height: 800.0,
        }
    }
    fn record(presentation: &str, owner: Option<&str>) -> WindowRecord {
        WindowRecord {
            instance_id: uuid::Uuid::new_v4().to_string(),
            app_id: "com.example.app".into(),
            window_id: "window".into(),
            declaration: declaration(presentation, "single"),
            owner_session: owner.map(String::from),
            bounds: bounds(),
            scale: 2.0,
        }
    }
    #[tokio::test]
    async fn late_frame_request_cannot_displace_the_current_application() {
        let policy = std::sync::Arc::new(std::sync::Mutex::new(WindowPolicy::default()));
        let slow_a = policy.lock().unwrap().begin_frame("com.example.a", "main");
        let (finish_a, ready_a) = tokio::sync::oneshot::channel();
        let pending_policy = policy.clone();
        let pending_a = tokio::spawn(async move {
            ready_a.await.unwrap();
            pending_policy.lock().unwrap().bind_requested(
                &slow_a,
                "a",
                "com.example.a",
                "main",
                "ui/main.html",
                "ui/main.html",
            )
        });
        let fast_b = policy.lock().unwrap().begin_frame("com.example.b", "main");
        policy
            .lock()
            .unwrap()
            .bind_requested(
                &fast_b,
                "b",
                "com.example.b",
                "main",
                "ui/main.html",
                "ui/main.html",
            )
            .unwrap();
        finish_a.send(()).unwrap();
        let late = pending_a.await.unwrap();
        assert!(late.is_err(), "A finishing after B must not revoke B");
        let policy = policy.lock().unwrap();
        assert_eq!(
            policy.authorize("b", "main").unwrap().app_id,
            "com.example.b"
        );
        assert!(policy.authorize("a", "main").is_err());
    }
    #[test]
    fn delayed_native_caller_cannot_capture_its_replacements_frame_generation() {
        let mut policy = WindowPolicy::default();
        let old_instance = record("floatingPin", None).instance_id;
        let current = record("floatingPin", None);
        let current_instance = current.instance_id.clone();
        policy.windows.insert("pin".into(), current);
        assert!(policy
            .begin_native_frame("com.example.app", "pin", Some(&old_instance))
            .is_err());
        assert!(policy
            .begin_native_frame("com.example.app", "pin", None)
            .is_err());
        assert!(policy
            .begin_native_frame("com.example.app", "pin", Some(&current_instance))
            .is_ok());
        assert!(policy
            .begin_native_frame("com.example.app", "main", None)
            .is_ok());
    }
    #[test]
    fn frame_request_cannot_bind_to_a_recreated_native_window() {
        let mut policy = WindowPolicy::default();
        policy
            .windows
            .insert("pin".into(), record("floatingPin", None));
        let old = policy.begin_frame("com.example.app", "pin");
        policy
            .windows
            .insert("pin".into(), record("floatingPin", None));
        assert!(policy
            .bind_requested(
                &old,
                "stale",
                "com.example.app",
                "pin",
                "ui/window.html",
                "ui/main.html"
            )
            .is_err());
        assert!(policy.sessions.is_empty());
    }
    #[test]
    fn application_cleanup_invalidates_inflight_main_frame_requests() {
        let mut policy = WindowPolicy::default();
        let pending = policy.begin_frame("com.example.app", "main");
        policy.revoke_app("com.example.app");
        assert!(policy
            .bind_requested(
                &pending,
                "stale",
                "com.example.app",
                "main",
                "ui/main.html",
                "ui/main.html"
            )
            .is_err());
    }
    #[test]
    fn missing_native_window_gets_a_fresh_generation_before_delayed_destroy() {
        let mut policy = WindowPolicy::default();
        let old = record("floatingPin", None);
        let old_instance = old.instance_id.clone();
        policy.windows.insert("pin".into(), old.clone());
        policy
            .bind(
                "old-session",
                "com.example.app",
                "pin",
                "ui/window.html",
                "ui/main.html",
            )
            .unwrap();

        let replacement_instance = policy.instance_for_open("pin", false);
        assert_eq!(policy.remove_window("pin", None).unwrap(), ["old-session"]);
        policy.windows.insert(
            "pin".into(),
            WindowRecord {
                instance_id: replacement_instance.clone(),
                ..old
            },
        );
        policy
            .bind(
                "current-session",
                "com.example.app",
                "pin",
                "ui/window.html",
                "ui/main.html",
            )
            .unwrap();

        assert!(
            policy.remove_window("pin", Some(&old_instance)).is_none(),
            "delayed predecessor destruction must leave the replacement intact"
        );
        assert_ne!(replacement_instance, old_instance);
        assert!(policy.authorize("current-session", "pin").is_ok());
        assert!(policy.authorize("old-session", "pin").is_err());
        assert_eq!(policy.instance_for_open("pin", true), replacement_instance);
    }
    #[test]
    fn shutdown_starts_once_and_denies_new_work_until_and_after_completion() {
        let state = ShutdownPolicy::default();
        assert!(!state.is_closing());
        assert!(!state.is_complete());
        assert!(state.begin());
        assert!(!state.begin());
        assert!(state.is_closing());
        assert!(!state.is_complete());
        state.complete();
        assert!(state.is_closing());
        assert!(state.is_complete());
        assert!(!state.begin());
    }
    #[test]
    fn derived_flags_preserve_panels_and_make_overlays_transparent_and_fixed() {
        assert_eq!(
            window_flags("bottomPanel"),
            WindowFlags {
                transparent: false,
                resizable: true
            }
        );
        assert_eq!(
            window_flags("centeredDialog"),
            WindowFlags {
                transparent: false,
                resizable: true
            }
        );
        assert_eq!(
            window_flags("floatingPin"),
            WindowFlags {
                transparent: false,
                resizable: true
            }
        );
        assert_eq!(
            window_flags("fullscreenOverlay"),
            WindowFlags {
                transparent: true,
                resizable: false
            }
        );
    }
    #[test]
    fn delayed_destroy_event_cannot_revoke_a_reopened_stable_window() {
        let mut policy = WindowPolicy::default();
        let current = record("floatingPin", None);
        let instance = current.instance_id.clone();
        policy.windows.insert("pin".into(), current);
        policy
            .bind(
                "current",
                "com.example.app",
                "pin",
                "ui/window.html",
                "ui/main.html",
            )
            .unwrap();
        assert!(policy.remove_window("pin", Some("old-instance")).is_none());
        assert!(policy.authorize("current", "pin").is_ok());
        assert_eq!(
            policy.remove_window("pin", Some(&instance)).unwrap(),
            ["current"]
        );
        assert!(policy.authorize("current", "pin").is_err());
    }
    #[test]
    fn disable_uninstall_replacement_and_shutdown_revoke_every_app_window_and_session() {
        let mut policy = WindowPolicy::default();
        for (label, app_id, presentation) in [
            ("pin-a", "com.example.app", "floatingPin"),
            ("pin-b", "com.example.app", "floatingPin"),
            ("overlay", "com.example.app", "fullscreenOverlay"),
            ("other", "com.other.app", "floatingPin"),
        ] {
            let mut window = record(presentation, None);
            window.app_id = app_id.into();
            policy.windows.insert(label.into(), window);
            policy
                .bind(label, app_id, label, "ui/window.html", "ui/main.html")
                .unwrap();
        }
        policy
            .bind(
                "main-session",
                "com.example.app",
                "main",
                "ui/main.html",
                "ui/main.html",
            )
            .unwrap();
        let (labels, mut sessions) = policy.revoke_app("com.example.app");
        sessions.sort();
        assert_eq!(labels, ["overlay", "pin-a", "pin-b"]);
        assert_eq!(sessions, ["main-session", "overlay", "pin-a", "pin-b"]);
        assert_eq!(policy.windows.keys().collect::<Vec<_>>(), ["other"]);
        assert!(policy.authorize("pin-a", "pin-a").is_err());
        assert!(policy.authorize("other", "other").is_ok());
        assert_eq!(policy.revoke_app("com.example.app"), (vec![], vec![]));
    }
    #[test]
    fn single_instances_reuse_stable_labels_and_multiple_pins_are_unpredictable() {
        let policy = WindowPolicy::default();
        let single = declaration("bottomPanel", "single");
        assert_eq!(
            policy
                .plan_open("com.example.app", "history", &single)
                .unwrap()
                .label,
            policy
                .plan_open("com.example.app", "history", &single)
                .unwrap()
                .label
        );
        let multiple = declaration("floatingPin", "multiple");
        let a = policy
            .plan_open("com.example.app", "pin", &multiple)
            .unwrap()
            .label;
        let b = policy
            .plan_open("com.example.app", "pin", &multiple)
            .unwrap()
            .label;
        assert_ne!(a, b);
        assert!(a.len() >= 50);
    }
    #[test]
    fn cap_is_per_app_and_overlay_replacement_is_planned_before_show() {
        let mut policy = WindowPolicy::default();
        for n in 0..8 {
            policy
                .windows
                .insert(format!("pin-{n}"), record("floatingPin", None));
        }
        assert!(policy
            .plan_open(
                "com.example.app",
                "pin",
                &declaration("floatingPin", "multiple")
            )
            .is_err());
        assert!(policy
            .plan_open(
                "com.other.app",
                "pin",
                &declaration("floatingPin", "multiple")
            )
            .is_ok());
        policy.windows.get_mut("pin-0").unwrap().declaration =
            declaration("fullscreenOverlay", "single");
        let plan = policy
            .plan_open(
                "com.example.app",
                "recording-overlay",
                &declaration("fullscreenOverlay", "single"),
            )
            .unwrap();
        assert_eq!(plan.replace, ["pin-0"]);
        assert!(plan.created);
        let single = declaration("centeredDialog", "single");
        let stable = policy
            .plan_open("com.other.app", "dialog", &single)
            .unwrap()
            .label;
        let mut existing = record("centeredDialog", None);
        existing.app_id = "com.other.app".into();
        policy.windows.insert(stable.clone(), existing);
        assert!(
            !policy
                .plan_open("com.other.app", "dialog", &single)
                .unwrap()
                .created
        );
    }
    #[test]
    fn layout_preserves_clipboard_and_uses_one_monitor_for_overlay_and_pin() {
        assert_eq!(
            layout("bottomPanel", bounds()).unwrap(),
            Rect {
                x: -1000.0,
                y: 590.0,
                width: 1000.0,
                height: 260.0
            }
        );
        assert_eq!(
            layout("centeredDialog", bounds()).unwrap(),
            Rect {
                x: -950.0,
                y: 140.0,
                width: 900.0,
                height: 620.0
            }
        );
        assert_eq!(layout("fullscreenOverlay", bounds()).unwrap(), bounds());
        assert_eq!(
            layout("floatingPin", bounds()).unwrap(),
            Rect {
                x: -800.0,
                y: 250.0,
                width: 600.0,
                height: 400.0
            }
        );
        assert!(layout("unknown", bounds()).is_err());
    }
    #[test]
    fn pin_drag_and_resize_stay_inside_the_selected_monitor() {
        assert_eq!(
            clamp_pin(
                Rect {
                    x: 1000.0,
                    y: -300.0,
                    width: 2000.0,
                    height: 400.0
                },
                bounds()
            )
            .unwrap(),
            Rect {
                x: -1000.0,
                y: 50.0,
                width: 1000.0,
                height: 400.0
            }
        );
        assert_eq!(
            clamp_pin(
                Rect {
                    x: -200.0,
                    y: 800.0,
                    width: 600.0,
                    height: 400.0
                },
                bounds()
            )
            .unwrap(),
            Rect {
                x: -600.0,
                y: 450.0,
                width: 600.0,
                height: 400.0
            }
        );
        assert!(clamp_pin(
            Rect {
                x: f64::NAN,
                ..bounds()
            },
            bounds()
        )
        .is_err());
    }
    #[test]
    fn sizes_regions_and_moves_are_finite_and_clamped_to_monitor() {
        assert_eq!(
            clamp_size(2000.0, 4000.0, bounds()).unwrap(),
            Rect {
                x: -1000.0,
                y: 50.0,
                width: 1000.0,
                height: 800.0
            }
        );
        for size in [f64::NAN, f64::INFINITY, 0.0, -1.0, 4097.0] {
            assert!(clamp_size(size, 100.0, bounds()).is_err());
        }
        assert_eq!(
            clamp_rect(
                Rect {
                    x: -1100.0,
                    y: 0.0,
                    width: 500.0,
                    height: 200.0
                },
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 1000.0,
                    height: 800.0
                }
            )
            .unwrap(),
            Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 200.0
            }
        );
        assert!(clamp_rect(
            Rect {
                x: f64::NAN,
                ..bounds()
            },
            bounds()
        )
        .is_err());
    }
    #[test]
    fn sessions_reject_main_frames_cross_window_stale_and_wrong_presentations() {
        let mut policy = WindowPolicy::default();
        policy
            .windows
            .insert("overlay".into(), record("fullscreenOverlay", None));
        policy
            .windows
            .insert("pin".into(), record("floatingPin", None));
        policy
            .bind(
                "main-session",
                "com.example.app",
                "main",
                "ui/main.html",
                "ui/main.html",
            )
            .unwrap();
        policy
            .bind(
                "overlay-session",
                "com.example.app",
                "overlay",
                "ui/window.html",
                "ui/main.html",
            )
            .unwrap();
        policy
            .bind(
                "pin-session",
                "com.example.app",
                "pin",
                "ui/window.html",
                "ui/main.html",
            )
            .unwrap();
        assert!(policy
            .bind(
                "forged",
                "com.other.app",
                "pin",
                "ui/window.html",
                "ui/main.html"
            )
            .is_err());
        assert!(policy
            .bind(
                "forged",
                "com.example.app",
                "pin",
                "ui/main.html",
                "ui/main.html"
            )
            .is_err());
        for (session, label, control) in [
            ("main-session", "main", "close"),
            ("pin-session", "overlay", "close"),
            ("missing", "pin", "close"),
            ("overlay-session", "overlay", "resize"),
            ("overlay-session", "overlay", "drag"),
            ("pin-session", "pin", "input-region"),
        ] {
            assert!(policy.control(session, label, control).is_err());
        }
        assert!(policy.control("pin-session", "pin", "resize").is_ok());
        assert!(policy.control("pin-session", "pin", "drag").is_ok());
        assert!(policy
            .control("overlay-session", "overlay", "input-region")
            .is_ok());
        assert!(policy.control("overlay-session", "overlay", "hide").is_ok());
        assert!(policy.control("pin-session", "pin", "hide").is_err());
        assert!(policy.authorize("overlay-session", "overlay").is_ok());
        assert_eq!(policy.remove_window("pin", None).unwrap(), ["pin-session"]);
        assert!(policy.control("pin-session", "pin", "close").is_err());
    }
    #[test]
    fn navigating_main_to_another_app_revokes_the_previous_frame_authority() {
        let mut policy = WindowPolicy::default();
        policy
            .bind("old", "com.old.app", "main", "ui/main.html", "ui/main.html")
            .unwrap();
        let displaced = policy
            .bind("new", "com.new.app", "main", "ui/main.html", "ui/main.html")
            .unwrap();
        assert_eq!(displaced, ["old"]);
        assert!(policy.authorize("old", "main").is_err());
        assert_eq!(
            policy.authorize("new", "main").unwrap().app_id,
            "com.new.app"
        );
    }
    #[test]
    fn frame_ownership_cleanup_is_scoped_and_binding_replacement_revokes_old_session() {
        let mut policy = WindowPolicy::default();
        policy
            .windows
            .insert("pin-a".into(), record("floatingPin", Some("main-a")));
        policy
            .windows
            .insert("pin-b".into(), record("floatingPin", Some("main-b")));
        assert_eq!(policy.owned_by_session("main-a"), ["pin-a"]);
        policy
            .bind(
                "old",
                "com.example.app",
                "pin-a",
                "ui/window.html",
                "ui/main.html",
            )
            .unwrap();
        policy
            .bind(
                "new",
                "com.example.app",
                "pin-a",
                "ui/window.html",
                "ui/main.html",
            )
            .unwrap();
        assert!(policy.authorize("old", "pin-a").is_err());
        assert!(policy.authorize("new", "pin-a").is_ok());
    }
}
