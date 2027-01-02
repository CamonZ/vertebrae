//! The operating system this daemon runs on and the command-line tools
//! workflow steps can use there.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use vertebrae_installer::{find_in_search_path, is_executable_file};

/// Every location needs Git, so its absence is reported as `false`.
const REQUIRED_TOOL: &str = "git";

/// Reported only when present. Sacrum treats any `false` entry as a degraded
/// location, and a machine without Docker can still run most work. Leaving the
/// entry out blocks just the tasks that ask for the tool.
const OPTIONAL_TOOLS: [&str; 6] = ["bun", "cargo", "docker", "gh", "node", "python3"];

/// macOS ships stand-ins here that only work once developer tools are installed.
const MACOS_SHIM_DIR: &str = "/usr/bin";
const MACOS_SHIMS: [&str; 2] = ["git", "python3"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostPlatform {
    MacOs {
        /// Places the active developer directory can be, most specific first.
        developer_dirs: Vec<PathBuf>,
    },
    Other {
        os: String,
    },
}

impl HostPlatform {
    pub fn current() -> Self {
        match std::env::consts::OS {
            "macos" => Self::MacOs {
                developer_dirs: macos_developer_dirs(std::env::var_os("DEVELOPER_DIR").as_deref()),
            },
            os => Self::Other { os: os.to_owned() },
        }
    }

    /// The name Sacrum matches `os:` placement requirements against.
    pub fn os(&self) -> &str {
        match self {
            Self::MacOs { .. } => "macos",
            Self::Other { os } => os,
        }
    }

    /// Look up tool readiness in `search_path` without running anything.
    pub fn tools(&self, search_path: &str) -> BTreeMap<String, bool> {
        let mut tools: BTreeMap<_, _> = OPTIONAL_TOOLS
            .into_iter()
            .filter(|name| self.has_tool(name, search_path))
            .map(|name| (name.to_owned(), true))
            .collect();

        tools.insert(
            REQUIRED_TOOL.to_owned(),
            self.has_tool(REQUIRED_TOOL, search_path),
        );
        if self.developer_tool("xcodebuild").is_some() {
            tools.insert("xcode".to_owned(), true);
        }

        tools
    }

    fn has_tool(&self, name: &str, search_path: &str) -> bool {
        self.executable(name, search_path).is_some()
    }

    /// What runs as `name` in `search_path`. Running one of the stand-ins of
    /// macOS can open an installer, so those are not returned.
    pub(crate) fn executable(&self, name: &str, search_path: &str) -> Option<PathBuf> {
        let executable = find_in_search_path(name, OsStr::new(search_path))?;
        let is_shim = matches!(self, Self::MacOs { .. })
            && MACOS_SHIMS.contains(&name)
            && executable.parent() == Some(Path::new(MACOS_SHIM_DIR));

        (!is_shim || self.developer_tool(name).is_some()).then_some(executable)
    }

    /// A program of the active developer directory of macOS.
    pub(crate) fn developer_tool(&self, name: &str) -> Option<PathBuf> {
        let Self::MacOs { developer_dirs } = self else {
            return None;
        };

        // A dangling selection still counts as the active one: `xcrun` fails
        // on it instead of trying the next directory.
        let active = developer_dirs
            .iter()
            .find(|dir| dir.symlink_metadata().is_ok())?;
        let tool = active.join("usr/bin").join(name);
        is_executable_file(&tool).then_some(tool)
    }
}

/// Follows `xcode-select`: `DEVELOPER_DIR` wins, then the selected directory,
/// then the default install locations.
fn macos_developer_dirs(developer_dir: Option<&OsStr>) -> Vec<PathBuf> {
    match developer_dir.filter(|dir| !dir.is_empty()).map(Path::new) {
        Some(dir) => vec![dir.join("Contents/Developer"), dir.to_path_buf()],
        None => [
            "/var/db/xcode_select_link",
            "/Applications/Xcode.app/Contents/Developer",
            "/Library/Developer/CommandLineTools",
        ]
        .map(PathBuf::from)
        .to_vec(),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use vertebrae_test_executables::fake_executable;

    fn install(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir).unwrap();
        fake_executable(dir, name, "").unwrap();
    }

    /// Any mix of installed tools and developer tools, on macOS and Linux,
    /// against the documented reporting policy.
    #[hegel::test(test_cases = 64)]
    fn reports_exactly_the_usable_tools(tc: hegel::TestCase) {
        use hegel::generators as gs;

        let temp = tempfile::tempdir().unwrap();
        let path_dir = temp.path().join("bin");
        let developer_dir = temp.path().join("Developer");
        let on_macos = tc.draw(gs::booleans());
        let has_xcode = tc.draw(gs::booleans());
        let mut expected = BTreeMap::from([("git".to_owned(), false)]);

        for name in OPTIONAL_TOOLS.into_iter().chain([REQUIRED_TOOL]) {
            if tc.draw(gs::booleans()) {
                install(&path_dir, name);
                expected.insert(name.to_owned(), true);
            }
        }
        if has_xcode {
            install(&developer_dir.join("usr/bin"), "xcodebuild");
        }
        // The `xcodebuild` stand-in is on every Mac and proves nothing.
        install(&path_dir, "xcodebuild");
        if on_macos && has_xcode {
            expected.insert("xcode".to_owned(), true);
        }

        let platform = if on_macos {
            HostPlatform::MacOs {
                developer_dirs: vec![developer_dir],
            }
        } else {
            HostPlatform::Other { os: "linux".into() }
        };

        assert_eq!(platform.tools(path_dir.to_str().unwrap()), expected);
        assert_eq!(platform.os(), if on_macos { "macos" } else { "linux" });
    }

    #[test]
    fn macos_git_stand_in_needs_developer_tools() {
        let temp = tempfile::tempdir().unwrap();
        let selected = temp.path().join("selected");
        let fallback = temp.path().join("fallback");
        install(&fallback.join("usr/bin"), "git");
        let platform = HostPlatform::MacOs {
            developer_dirs: vec![selected.clone(), fallback],
        };
        let has_shim = Path::new("/usr/bin/git").is_file();

        assert_eq!(platform.tools("/usr/bin")["git"], has_shim);

        std::os::unix::fs::symlink(temp.path().join("deleted"), &selected).unwrap();
        assert!(!platform.tools("/usr/bin")["git"]);
    }

    #[test]
    fn files_without_execute_permission_are_not_tools() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("git"), "").unwrap();
        let platform = HostPlatform::Other { os: "linux".into() };

        assert!(!platform.tools(temp.path().to_str().unwrap())["git"]);
    }

    #[test]
    fn developer_dir_override_replaces_the_system_selection() {
        let overridden = macos_developer_dirs(Some(OsStr::new("/Applications/Xcode-beta.app")));

        assert_eq!(
            overridden,
            [
                "/Applications/Xcode-beta.app/Contents/Developer",
                "/Applications/Xcode-beta.app"
            ]
            .map(PathBuf::from)
        );
        assert_eq!(
            macos_developer_dirs(None),
            macos_developer_dirs(Some(OsStr::new("")))
        );
    }
}
