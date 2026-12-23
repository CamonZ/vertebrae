//! Security guards for the local `ChatRuntimeClient` Unix domain socket:
//! 1. Peer credential extraction (`LOCAL_PEERPID` + `getpeereid` on macOS, `SO_PEERCRED` on Linux).
//! 2. Peer-PID ancestry and process-group verification blocking same-UID daemon-spawned
//!    agent/harness/script subprocesses from self-approving permissions or opening sessions.
//! 3. Canonicalized project-root / worktree path allowlisting.

use std::collections::HashSet;
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use tokio::net::UnixStream;

/// Verified peer process credentials obtained from the kernel for a UDS connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCredentials {
    pub pid: u32,
    pub uid: u32,
}

/// Extract peer PID and UID from an accepted `UnixStream` using OS-native socket options.
pub fn peer_credentials(stream: &UnixStream) -> io::Result<PeerCredentials> {
    let fd = stream.as_raw_fd();
    peer_credentials_from_fd(fd)
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn peer_credentials_from_fd(fd: std::os::fd::RawFd) -> io::Result<PeerCredentials> {
    // SAFETY: getsockopt with SOL_LOCAL + LOCAL_PEERPID writes a pid_t into `pid`.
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

    // SAFETY: getpeereid writes effective UID and GID of the peer into euid/egid.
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
fn peer_credentials_from_fd(fd: std::os::fd::RawFd) -> io::Result<PeerCredentials> {
    // SAFETY: getsockopt with SOL_SOCKET + SO_PEERCRED writes a libc::ucred.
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

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn peer_credentials_from_fd(_fd: std::os::fd::RawFd) -> io::Result<PeerCredentials> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "peer credential verification is only supported on macOS and Linux",
    ))
}

/// Parent PID and process group ID for a live OS process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProcessInfo {
    ppid: u32,
    pgid: u32,
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn query_process_info(pid: u32) -> Option<ProcessInfo> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: proc_pidinfo writes `proc_bsdinfo` for `pid` into `info`.
    let ret = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast::<libc::c_void>(),
            size,
        )
    };
    if ret <= 0 || (ret as usize) < std::mem::size_of::<libc::proc_bsdinfo>() {
        return None;
    }
    Some(ProcessInfo {
        ppid: info.pbi_ppid,
        pgid: info.pbi_pgid,
    })
}

#[cfg(target_os = "linux")]
fn query_process_info(pid: u32) -> Option<ProcessInfo> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Format: `<pid> (<comm>) <state> <ppid> <pgrp> ...`
    // Find the last ')' to safely skip process names containing spaces or parens.
    let close_paren = stat.rfind(')')?;
    let rest = stat.get(close_paren + 2..)?;
    let mut fields = rest.split_whitespace();
    let _state = fields.next()?;
    let ppid: u32 = fields.next()?.parse().ok()?;
    let pgid: u32 = fields.next()?.parse().ok()?;
    Some(ProcessInfo { ppid, pgid })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn query_process_info(_pid: u32) -> Option<ProcessInfo> {
    None
}

#[allow(unsafe_code)]
fn current_euid() -> u32 {
    // SAFETY: geteuid has no preconditions and always succeeds.
    unsafe { libc::geteuid() }
}

const MAX_ANCESTRY_DEPTH: usize = 64;

struct GuardState {
    blocked_pgids: HashSet<u32>,
    blocked_pids: HashSet<u32>,
    block_daemon_descendants: bool,
    server_pid: u32,
}

/// Verifies connecting UDS peers against same-UID ownership, daemon-managed
/// agent process groups, and daemon child ancestry.
#[derive(Clone)]
pub struct ProcessAncestryGuard {
    state: Arc<RwLock<GuardState>>,
}

impl Default for ProcessAncestryGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessAncestryGuard {
    /// Create a guard that blocks any process descending from the current daemon
    /// PID (excluding same-PID in-process connections) as well as any explicitly
    /// registered agent/harness/script PIDs or process groups.
    pub fn new() -> Self {
        Self {
            state: Arc::new(RwLock::new(GuardState {
                blocked_pgids: HashSet::new(),
                blocked_pids: HashSet::new(),
                block_daemon_descendants: true,
                server_pid: std::process::id(),
            })),
        }
    }

    /// Register a daemon-spawned agent/harness/script process group ID as blocked.
    pub fn register_agent_process_group(&self, pgid: u32) {
        self.state
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .blocked_pgids
            .insert(pgid);
    }

    /// Unregister a process group ID once the managed process group has exited.
    pub fn unregister_agent_process_group(&self, pgid: u32) {
        self.state
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .blocked_pgids
            .remove(&pgid);
    }

    /// Register a daemon-spawned child PID as blocked.
    pub fn register_agent_pid(&self, pid: u32) {
        self.state
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .blocked_pids
            .insert(pid);
    }

    /// Unregister a child PID once it has exited.
    pub fn unregister_agent_pid(&self, pid: u32) {
        self.state
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .blocked_pids
            .remove(&pid);
    }

    /// Verify that `creds` belongs to the current effective user and does not
    /// descend from any daemon-spawned agent/harness/script process group.
    pub fn verify_peer(&self, creds: PeerCredentials) -> Result<(), String> {
        let expected_uid = current_euid();
        if creds.uid != expected_uid {
            return Err(format!(
                "peer UID {} does not match daemon UID {expected_uid}",
                creds.uid
            ));
        }
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        verify_ancestry_chain(&state, creds.pid)
    }
}

fn verify_ancestry_chain(state: &GuardState, peer_pid: u32) -> Result<(), String> {
    let mut cursor = peer_pid;
    let mut visited = HashSet::with_capacity(16);
    let mut reached_root = false;

    for _ in 0..MAX_ANCESTRY_DEPTH {
        if !visited.insert(cursor) {
            return Err(format!(
                "peer PID {peer_pid} ancestry contains a cycle at PID {cursor}"
            ));
        }
        if state.blocked_pids.contains(&cursor) {
            return Err(format!(
                "peer PID {peer_pid} descends from blocked daemon-managed process {cursor}"
            ));
        }
        if state.block_daemon_descendants
            && peer_pid != state.server_pid
            && cursor == state.server_pid
        {
            return Err(format!(
                "peer PID {peer_pid} is a descendant of daemon PID {}",
                state.server_pid
            ));
        }

        let Some(info) = query_process_info(cursor) else {
            if cursor == peer_pid {
                return Err(format!(
                    "failed to query process info for connecting peer PID {peer_pid}"
                ));
            }
            reached_root = true;
            break;
        };
        if state.blocked_pgids.contains(&info.pgid) {
            return Err(format!(
                "peer PID {peer_pid} belongs to blocked daemon-managed process group {}",
                info.pgid
            ));
        }
        if info.ppid <= 1 || info.ppid == cursor {
            reached_root = true;
            break;
        }
        cursor = info.ppid;
    }

    if !reached_root {
        return Err(format!(
            "peer PID {peer_pid} ancestry exceeded maximum depth ({MAX_ANCESTRY_DEPTH})"
        ));
    }
    Ok(())
}

type RootProvider = Arc<dyn Fn() -> Vec<PathBuf> + Send + Sync>;

#[derive(Clone)]
enum RootSource {
    AllowAll,
    Static(Arc<Vec<PathBuf>>),
    Dynamic(RootProvider),
}

/// Canonicalized project-root and worktree allowlist for `working_dir` and `worktree_path`.
#[derive(Clone)]
pub struct PathAuthorizer {
    source: RootSource,
}

impl std::fmt::Debug for PathAuthorizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.source {
            RootSource::AllowAll => f.write_str("PathAuthorizer::AllowAll"),
            RootSource::Static(roots) => f
                .debug_tuple("PathAuthorizer::Static")
                .field(roots)
                .finish(),
            RootSource::Dynamic(_) => f.write_str("PathAuthorizer::Dynamic(..)"),
        }
    }
}

impl PathAuthorizer {
    /// Allow any path (explicit opt-in for unit tests that do not test path allowlisting).
    pub fn allow_all() -> Self {
        Self {
            source: RootSource::AllowAll,
        }
    }

    /// Restrict `working_dir` and `worktree_path` requests to paths that canonicalize
    /// inside one of the provided authorized project roots or worktrees.
    pub fn with_roots(roots: Vec<PathBuf>) -> Self {
        let canonical_roots = roots
            .into_iter()
            .filter_map(|root| std::fs::canonicalize(&root).ok().or(Some(root)))
            .collect();
        Self {
            source: RootSource::Static(Arc::new(canonical_roots)),
        }
    }

    /// Resolve authorized project roots dynamically on each authorization check.
    ///
    /// If the provider returns an empty list (no projects registered), all paths
    /// are allowed, matching the zero-projects daemon startup behavior.
    pub fn with_root_provider(provider: RootProvider) -> Self {
        Self {
            source: RootSource::Dynamic(provider),
        }
    }

    /// Validate `requested` by canonicalizing it and checking it against authorized roots.
    pub fn authorize_path(&self, requested: &Path) -> Result<PathBuf, String> {
        let canonical = std::fs::canonicalize(requested).map_err(|err| {
            format!(
                "working_dir '{}' could not be canonicalized: {err}",
                requested.display()
            )
        })?;

        let dynamic_roots;
        let roots: &[PathBuf] = match &self.source {
            RootSource::AllowAll => return Ok(canonical),
            RootSource::Static(roots) => roots.as_slice(),
            RootSource::Dynamic(provider) => {
                dynamic_roots = provider();
                if dynamic_roots.is_empty() {
                    return Ok(canonical);
                }
                dynamic_roots.as_slice()
            }
        };

        let requested_git_common_dir = canonical_git_common_dir(&canonical);

        for root in roots.iter() {
            let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
            if canonical.starts_with(&canonical_root) {
                return Ok(canonical);
            }
            if let (Some(req_git), Some(root_git)) = (
                requested_git_common_dir.as_ref(),
                canonical_git_common_dir(&canonical_root),
            ) {
                if req_git == &root_git {
                    return Ok(canonical);
                }
            }
        }

        Err(format!(
            "path '{}' (canonical '{}') is outside authorized project roots",
            requested.display(),
            canonical.display()
        ))
    }
}

/// Resolve the canonical common `.git` directory for `canonical_path` (supporting
/// both primary repositories and linked sibling git worktrees).
fn canonical_git_common_dir(canonical_path: &Path) -> Option<PathBuf> {
    let mut current = if canonical_path.is_dir() {
        canonical_path
    } else {
        canonical_path.parent()?
    };

    loop {
        let dot_git = current.join(".git");
        if let Ok(meta) = std::fs::symlink_metadata(&dot_git) {
            if meta.is_dir() {
                return std::fs::canonicalize(&dot_git).ok();
            }
            if meta.is_file() {
                let contents = std::fs::read_to_string(&dot_git).ok()?;
                let raw_gitdir = contents.trim().strip_prefix("gitdir:")?.trim();
                let gitdir_path = Path::new(raw_gitdir);
                let resolved_gitdir = if gitdir_path.is_absolute() {
                    gitdir_path.to_path_buf()
                } else {
                    current.join(gitdir_path)
                };
                let canonical_gitdir = std::fs::canonicalize(&resolved_gitdir).ok()?;
                let commondir_file = canonical_gitdir.join("commondir");
                if let Ok(commondir_raw) = std::fs::read_to_string(&commondir_file) {
                    let trimmed = commondir_raw.trim();
                    if !trimmed.is_empty() {
                        let common_path = Path::new(trimmed);
                        let resolved_common = if common_path.is_absolute() {
                            common_path.to_path_buf()
                        } else {
                            canonical_gitdir.join(common_path)
                        };
                        return std::fs::canonicalize(&resolved_common).ok();
                    }
                }
                return Some(canonical_gitdir);
            }
        }
        current = current.parent()?;
    }
}
