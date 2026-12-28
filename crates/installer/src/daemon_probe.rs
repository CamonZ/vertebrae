//! Minimal Unix domain socket handshake probe for verifying daemon identity
//! during upgrades and service reloads without pulling in `vertebrae-chat-runtime`.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Current UDS wire protocol version (must match `vertebrae_chat_runtime::uds::PROTOCOL_VERSION`).
pub const PROTOCOL_VERSION: u32 = 3;

/// Current storage schema version (must match `vertebrae_chat_runtime::store::CURRENT_SCHEMA_VERSION`).
pub const STORAGE_SCHEMA_VERSION: u32 = 10;

/// Maximum allowed frame payload size (32 MiB).
const MAX_FRAME_BYTES: u32 = 32 * 1024 * 1024;

/// Maximum Unix domain socket path length in bytes to stay safely below the
/// macOS 104-byte `sockaddr_un.sun_path` limit (including trailing NUL).
pub const MAX_UNIX_SOCKET_PATH_BYTES: usize = 103;

/// Subdirectory under the daemon data dir dedicated to the client control UDS.
pub const IPC_DIR_NAME: &str = "ipc";

/// Filename of the local chat runtime control socket.
pub const CHAT_RUNTIME_SOCKET_NAME: &str = "chat-runtime.sock";

/// Verified peer process credentials obtained from the kernel for a UDS connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCredentials {
    pub pid: u32,
    pub uid: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Hello {
    protocol_version: u32,
    storage_schema_version: u32,
    daemon_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum HandshakeResult {
    Accepted {
        daemon_version: String,
        protocol_version: u32,
        storage_schema_version: u32,
    },
    IncompatibleVersion {
        expected_protocol: u32,
        actual_protocol: u32,
        storage_schema_version: u32,
    },
    Rejected {
        reason: String,
    },
}

/// Errors returned when probing a daemon UDS socket.
#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error(
        "incompatible daemon version (expected protocol {expected_protocol}, actual {actual_protocol}, storage schema {storage_schema_version})"
    )]
    IncompatibleVersion {
        expected_protocol: u32,
        actual_protocol: u32,
        storage_schema_version: u32,
    },
    #[error("daemon rejected UDS connection: {reason}")]
    Rejected { reason: String },
    #[error("UDS I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("UDS protocol error: {0}")]
    Protocol(String),
}

/// Resolve the control socket path for `data_dir`, falling back to a short
/// per-user hashed directory under `/tmp` when `<data_dir>/ipc/chat-runtime.sock`
/// would exceed the macOS 104-byte `sun_path` limit.
#[cfg(unix)]
pub fn resolve_socket_path(data_dir: &Path) -> PathBuf {
    let preferred = data_dir.join(IPC_DIR_NAME).join(CHAT_RUNTIME_SOCKET_NAME);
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

#[cfg(unix)]
fn validate_socket_path(path: &Path) -> Result<(), ProbeError> {
    let len = path.as_os_str().as_encoded_bytes().len();
    if len > MAX_UNIX_SOCKET_PATH_BYTES {
        return Err(ProbeError::Protocol(format!(
            "socket path exceeds {MAX_UNIX_SOCKET_PATH_BYTES} bytes: {}",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(unix)]
fn write_frame(
    stream: &mut std::os::unix::net::UnixStream,
    value: &impl Serialize,
) -> Result<(), ProbeError> {
    let payload = serde_json::to_vec(value).map_err(|e| ProbeError::Protocol(e.to_string()))?;
    let len = u32::try_from(payload.len())
        .map_err(|_| ProbeError::Protocol("frame payload too large".to_owned()))?;
    if len > MAX_FRAME_BYTES {
        return Err(ProbeError::Protocol(
            "frame payload exceeds limit".to_owned(),
        ));
    }
    stream.write_all(&len.to_be_bytes())?;
    stream.write_all(&payload)?;
    stream.flush()?;
    Ok(())
}

#[cfg(unix)]
fn read_frame<T: for<'de> Deserialize<'de>>(
    stream: &mut std::os::unix::net::UnixStream,
) -> Result<Option<T>, ProbeError> {
    let mut len_buf = [0u8; 4];
    match stream.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(ProbeError::Io(error)),
    }
    let len = u32::from_be_bytes(len_buf);
    if len > MAX_FRAME_BYTES {
        return Err(ProbeError::Protocol(format!(
            "frame length {len} exceeds maximum {MAX_FRAME_BYTES}"
        )));
    }
    let mut payload = vec![0u8; len as usize];
    stream.read_exact(&mut payload)?;
    let value = serde_json::from_slice(&payload)
        .map_err(|e| ProbeError::Protocol(format!("invalid handshake JSON: {e}")))?;
    Ok(Some(value))
}

#[cfg(unix)]
fn exchange_hello(
    stream: &mut std::os::unix::net::UnixStream,
) -> Result<HandshakeResult, ProbeError> {
    let hello = Hello {
        protocol_version: PROTOCOL_VERSION,
        storage_schema_version: STORAGE_SCHEMA_VERSION,
        daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    write_frame(stream, &hello)?;
    let Some(handshake) = read_frame::<HandshakeResult>(stream)? else {
        return Err(ProbeError::Protocol(
            "daemon closed connection before completing handshake".to_owned(),
        ));
    };
    match &handshake {
        HandshakeResult::Accepted { .. } => Ok(handshake),
        HandshakeResult::IncompatibleVersion {
            expected_protocol,
            actual_protocol,
            storage_schema_version,
        } => Err(ProbeError::IncompatibleVersion {
            expected_protocol: *expected_protocol,
            actual_protocol: *actual_protocol,
            storage_schema_version: *storage_schema_version,
        }),
        HandshakeResult::Rejected { reason } => Err(ProbeError::Rejected {
            reason: reason.clone(),
        }),
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn peer_credentials(stream: &std::os::unix::net::UnixStream) -> io::Result<PeerCredentials> {
    use std::os::fd::AsRawFd;
    let fd = stream.as_raw_fd();
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&mut pid as *mut libc::pid_t).cast::<libc::c_void>(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    if pid <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("invalid peer PID from LOCAL_PEERPID: {pid}"),
        ));
    }
    let mut euid: libc::uid_t = 0;
    let mut egid: libc::gid_t = 0;
    let rc = unsafe { libc::getpeereid(fd, &mut euid, &mut egid) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(PeerCredentials {
        pid: pid as u32,
        uid: euid,
    })
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn peer_credentials(stream: &std::os::unix::net::UnixStream) -> io::Result<PeerCredentials> {
    use std::os::fd::AsRawFd;
    let fd = stream.as_raw_fd();
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast::<libc::c_void>(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    if cred.pid <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("invalid peer PID from SO_PEERCRED: {}", cred.pid),
        ));
    }
    Ok(PeerCredentials {
        pid: cred.pid as u32,
        uid: cred.uid,
    })
}

/// Connect to `socket_path`, verify peer PID matches `expected_pid`, and
/// complete the UDS `Hello` handshake within `timeout`.
#[cfg(unix)]
pub fn probe_daemon(
    socket_path: &Path,
    expected_pid: u32,
    timeout: Duration,
) -> Result<(), ProbeError> {
    validate_socket_path(socket_path)?;
    let mut stream = std::os::unix::net::UnixStream::connect(socket_path)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let peer = peer_credentials(&stream)?;
    if peer.pid != expected_pid {
        return Err(ProbeError::Protocol(format!(
            "chat socket belongs to PID {}, expected PID {expected_pid}",
            peer.pid
        )));
    }
    exchange_hello(&mut stream)?;
    Ok(())
}

/// Connect to `socket_path`, extract kernel-verified peer credentials, and
/// confirm the peer speaks the Vertebrae UDS handshake protocol (accepting
/// both compatible and version-mismatched daemons so an older daemon can still
/// be identified during upgrades).
#[cfg(unix)]
pub fn identify_daemon_peer(
    socket_path: &Path,
    timeout: Duration,
) -> Result<PeerCredentials, ProbeError> {
    validate_socket_path(socket_path)?;
    let mut stream = std::os::unix::net::UnixStream::connect(socket_path)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let peer = peer_credentials(&stream)?;
    match exchange_hello(&mut stream) {
        Ok(_) | Err(ProbeError::IncompatibleVersion { .. }) => Ok(peer),
        Err(error) => Err(error),
    }
}
