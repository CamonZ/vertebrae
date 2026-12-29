//! Local Unix domain socket (UDS) IPC server and client for `ChatRuntimeClient`.
//!
//! Security and framing invariants:
//! - macOS and Linux only (never binds a TCP/network listener).
//! - Socket parent directory is symlink-checked and `0o700`; socket file is `0o600`.
//! - Socket path is guarded against the macOS 104-byte `sun_path` limit.
//! - Framed big-endian `u32` length-prefixed JSON with bounded frame size and write timeouts.
//! - Explicit `Hello` version handshake (`protocol_version`, `storage_schema_version`, `daemon_version`).
//! - Separately versioned readiness probe for the updater, answered instead of `Hello`.
//! - Peer-PID ancestry guard (`LOCAL_PEERPID` on macOS / `SO_PEERCRED` on Linux) blocking
//!   daemon-spawned agent/harness/script child process groups from self-approving permissions.
//! - Canonicalized project-root allowlisting for `working_dir` and `worktree_path`.

#[cfg(unix)]
pub mod client;
#[cfg(unix)]
pub mod security;
#[cfg(unix)]
pub mod server;
pub mod wire;

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(unix)]
pub use client::{UdsChatRuntimeClient, UdsClientError};
#[cfg(unix)]
pub use security::{PathAuthorizer, PeerCredentials, ProcessAncestryGuard};
#[cfg(unix)]
pub use server::{ReadinessSource, UdsChatRuntimeServer, UdsServerConfig};
pub use wire::{
    ClientMessage, HandshakeResult, Hello, ServerMessage, MAX_FRAME_BYTES, PROTOCOL_VERSION,
};

/// Maximum Unix domain socket path length in bytes to stay safely below the
/// macOS 104-byte `sockaddr_un.sun_path` limit (including trailing NUL).
pub const MAX_UNIX_SOCKET_PATH_BYTES: usize = 103;

/// Default per-frame write timeout so stalled clients cannot block the server.
pub const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Subdirectory under the daemon data dir dedicated to the client control UDS
/// (kept strictly separate from `vtb-gate` tool sockets).
pub const IPC_DIR_NAME: &str = "ipc";

/// Filename of the local chat runtime control socket.
pub const CHAT_RUNTIME_SOCKET_NAME: &str = "chat-runtime.sock";

/// Directory holding the local chat runtime control socket.
pub fn socket_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(IPC_DIR_NAME)
}

/// Full path to the local chat runtime control socket under `data_dir`.
pub fn socket_path(data_dir: &Path) -> PathBuf {
    socket_dir(data_dir).join(CHAT_RUNTIME_SOCKET_NAME)
}

/// Resolve the control socket path for `data_dir`, falling back to a short
/// per-user hashed directory under `/tmp` when `<data_dir>/ipc/chat-runtime.sock`
/// would exceed the macOS 104-byte `sun_path` limit.
#[cfg(unix)]
pub fn resolve_socket_path(data_dir: &Path) -> PathBuf {
    let preferred = socket_path(data_dir);
    if validate_socket_path(&preferred).is_ok() {
        return preferred;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in data_dir.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    #[allow(unsafe_code)]
    let uid = unsafe { libc::geteuid() };
    PathBuf::from(format!("/tmp/vtb-ipc-{uid}-{hash:016x}")).join(CHAT_RUNTIME_SOCKET_NAME)
}

/// Validate that a Unix socket path fits within the macOS `sun_path` limit.
pub fn validate_socket_path(path: &Path) -> io::Result<()> {
    let bytes = path.as_os_str().as_encoded_bytes().len();
    if bytes > MAX_UNIX_SOCKET_PATH_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "UDS path length ({bytes} bytes) exceeds {MAX_UNIX_SOCKET_PATH_BYTES}-byte sun_path limit: {}",
                path.display()
            ),
        ));
    }
    Ok(())
}

/// Create (if needed), symlink-check, and `0o700`-lock the socket parent directory.
#[cfg(unix)]
pub fn prepare_socket_dir(directory: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    match std::fs::symlink_metadata(directory) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "UDS socket directory must not be a symlink: {}",
                        directory.display()
                    ),
                ));
            }
            if !metadata.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "UDS socket directory path is not a directory: {}",
                        directory.display()
                    ),
                ));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true).mode(0o700);
            builder.create(directory)?;
        }
        Err(err) => return Err(err),
    }

    let metadata = std::fs::symlink_metadata(directory)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "UDS socket directory changed unexpectedly: {}",
                directory.display()
            ),
        ));
    }

    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}
