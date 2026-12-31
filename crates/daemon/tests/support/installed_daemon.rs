use std::path::{Path, PathBuf};

/// The daemon as an installed binary, using the data in `home`.
///
/// macOS needs a copy, because a binary inside this checkout would use the
/// checkout's own data. Linux runs the one Cargo built, because launching a file
/// a test wrote can fail with ETXTBSY there.
pub fn installed_daemon(home: &Path) -> PathBuf {
    let built = PathBuf::from(env!("CARGO_BIN_EXE_vtb-daemon"));
    if !cfg!(target_os = "macos") {
        return built;
    }

    let installed = home.join("installed-vtb-daemon");
    if !installed.exists() {
        std::fs::copy(built, &installed).unwrap();
    }
    installed
}
