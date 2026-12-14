pub mod aspect;
pub mod controller;
pub mod mpv;
pub mod view;
pub mod preview;
pub mod proxy;
pub mod shorts_preload;
mod captions;
// mac-hdr (fork feature)
#[cfg(target_os = "macos")]
pub mod hdr_macos;
