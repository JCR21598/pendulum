//! Pendulum's platform core.
//!
//! The UI never touches the filesystem or starts processes itself. It sends [`contract::Request`]s,
//! which [`dispatch::Core`] validates and runs under the file ([`scope`]) and process
//! ([`process`]) policies. Nothing here depends on Tauri, so other transports can reuse it.

mod appdata;
pub mod artifacts;
mod atomic;
#[cfg_attr(not(windows), allow(dead_code))]
pub mod biber;
pub mod build;
pub mod builds;
pub mod contract;
pub mod diagnostics;
pub mod dispatch;
pub mod error;
pub mod files;
mod locks;
pub mod names;
pub mod ownership;
pub mod process;
pub mod qa;
pub mod recent;
pub mod recovery;
pub mod sandbox;
pub mod scope;
pub mod session;
pub mod settings;
pub mod synctex;
pub mod toolchain;
pub mod trust;
mod watch;
