pub(crate) mod auxiliary_platform;
pub mod auxiliary_policy;
pub mod auxiliary_window;
pub mod catalog;
pub mod commands;
pub(crate) mod external_command;
mod frame_resource;
pub mod frame_server;
mod github_proxy;
pub mod http_service;
pub mod install;
pub(crate) use install::development;
pub mod package;
pub mod protocol;
pub mod remote_install;

pub mod shortcuts;
mod video_host;
mod video_stream;
pub(crate) mod video_webview;

mod image_contract;
mod image_selection;

pub(crate) fn is_external_webview_label(label: &str) -> bool {
    label.starts_with(video_webview::EXTERNAL_WEBVIEW_LABEL_PREFIX)
}
