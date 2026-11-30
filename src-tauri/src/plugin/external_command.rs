#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PluginWindowTarget {
    pub app_id: String,
    pub window_id: String,
}
pub(crate) fn parse_target(value: &str) -> Option<PluginWindowTarget> {
    let (app_id, window_id) = value.split_once('/')?;
    let app = app_id.as_bytes();
    let valid_app = !app.is_empty()
        && app.len() <= 128
        && app.iter().any(|b| matches!(b, b'.' | b'-'))
        && app
            .first()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && app
            .last()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && app
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
        && app
            .windows(2)
            .all(|p| !(matches!(p[0], b'.' | b'-') && matches!(p[1], b'.' | b'-')));
    let valid_window = !window_id.is_empty()
        && window_id.len() <= 64
        && !window_id.starts_with('-')
        && !window_id.ends_with('-')
        && !window_id.contains("--")
        && window_id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    (valid_app && valid_window).then(|| PluginWindowTarget {
        app_id: app_id.into(),
        window_id: window_id.into(),
    })
}
pub(crate) fn system_command(app_id: &str, window_id: &str) -> Option<String> {
    parse_target(&format!("{app_id}/{window_id}")).map(|target| {
        format!(
            "attool --plugin-window {}/{}",
            target.app_id, target.window_id
        )
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_targets_are_bounded_generic_and_never_shell_arguments() {
        assert_eq!(
            parse_target("com.attson.image/capture-overlay"),
            Some(PluginWindowTarget {
                app_id: "com.attson.image".into(),
                window_id: "capture-overlay".into()
            })
        );
        assert_eq!(
            system_command("com.attson.clipboard", "history").as_deref(),
            Some("attool --plugin-window com.attson.clipboard/history")
        );
        for value in [
            "../pin",
            "com.attson.image/pin/other",
            "com.attson.image/--capture",
            "com.attson.image/pin;rm",
            "com.attson.image/pin\tother",
            "com.attson.image/pin\n",
            "com..attson.image/pin",
            "com.attson.image/",
        ] {
            assert!(parse_target(value).is_none(), "{value}");
        }
        assert!(parse_target(&format!("com.attson.image/{}", "x".repeat(65))).is_none());
        assert!(parse_target(&format!("{}/pin", "a".repeat(129))).is_none());
    }
}
