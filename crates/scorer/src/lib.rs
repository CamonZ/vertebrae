//! The scorer process (`vtb-scorer`) without its model: the one queue every
//! client shares, the user-only Unix socket it is served on, and the
//! lifecycle that starts it on demand and stops it once idle. The binary in
//! `vertebrae-code-scoring-runtime` runs [`run`] with the llama.cpp model;
//! the protocol and the client are in `vertebrae_code_scoring::{wire, scorer}`.
//! It does no git, splitting, routing, Sacrum or artifact work.

mod queue;
mod server;
mod state;

pub use server::{run, Config, Done, Exit, CAPACITY, IDLE};

use std::{ffi::OsString, path::PathBuf};

/// The data directory from `--data-dir <path>`, the only argument; `None`
/// when absent.
pub fn data_dir_argument(
    args: impl IntoIterator<Item = OsString>,
) -> Result<Option<PathBuf>, String> {
    let mut args = args.into_iter();

    match (args.next(), args.next(), args.next()) {
        (None, ..) => Ok(None),
        (Some(flag), Some(path), None) if flag == "--data-dir" => Ok(Some(path.into())),
        _ => Err("usage: vtb-scorer [--data-dir <path>]".into()),
    }
}

#[cfg(test)]
mod tests;
