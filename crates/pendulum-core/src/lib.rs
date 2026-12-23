//! Pendulum's platform core.
//!
//! The UI never touches the filesystem or starts processes itself. It sends [`contract::Request`]s,
//! which [`dispatch::Core`] validates and runs under the file ([`scope`]) and process
//! ([`process`]) policies. Nothing here depends on Tauri, so other transports can reuse it.

pub mod artifacts;
mod atomic;
pub mod contract;
pub mod dispatch;
pub mod error;
pub mod files;
mod locks;
pub mod names;
pub mod process;
pub mod qa;
pub mod recent;
pub mod recovery;
pub mod scope;
pub mod settings;
pub mod toolchain;
