//! Systems without a sandbox: builds are always refused.

use super::{Access, IsolationCapability, Job, Limits, Unavailable, Usage};
use crate::error::CoreError;
use std::ffi::OsString;
use std::io::{Empty, empty};
use std::path::{Path, PathBuf};

pub enum Tree {}

impl Tree {
    pub fn spawn(_: &Job, _: &Access, _: &Limits) -> Result<Self, CoreError> {
        check_support()?;
        unreachable!("check_support always fails here")
    }

    pub fn take_stdout(&mut self) -> Empty {
        empty()
    }

    pub fn take_stderr(&mut self) -> Empty {
        empty()
    }

    pub fn has_exited(&mut self) -> std::io::Result<bool> {
        match *self {}
    }

    pub fn usage(&self) -> Usage {
        match *self {}
    }

    pub fn kill(&mut self) -> Option<i32> {
        match *self {}
    }
}

pub fn check_support() -> Result<(), Unavailable> {
    Err(Unavailable::new(IsolationCapability::Files, "Pendulum has no sandbox for this operating system."))
}

pub fn print_files(_: &Path, _: &Path) -> (PathBuf, Vec<OsString>) {
    (PathBuf::new(), vec![])
}

pub fn base_env() -> Vec<(OsString, OsString)> {
    vec![]
}

pub fn system_dirs() -> Vec<PathBuf> {
    vec![]
}
