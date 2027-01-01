//! The staged, previous and installed files of a bundle update. Each operation
//! can be repeated after it was interrupted, and then ends the same way.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::bundle::TOOLS;
use crate::bundle_update::{Installation, failed, reached};
use crate::error::InstallerError;

const STAGING_DIRNAME: &str = "update-staging";
const APP_IN_IMAGE: &str = "Vertebrae.app";

pub(crate) struct BundleFiles {
    staging: PathBuf,
    app: Option<AppPaths>,
}

/// The app and its replacement share a directory, so renames can swap them.
struct AppPaths {
    installed: PathBuf,
    staged: PathBuf,
    previous: PathBuf,
}

impl BundleFiles {
    pub(crate) fn of(installation: &Installation) -> Result<Self, InstallerError> {
        let app = match installation {
            Installation::Headless => None,
            Installation::Desktop { app } => {
                let (Some(name), Some(_)) = (app.file_name(), app.parent()) else {
                    return Err(failed("find the app", app.display()));
                };
                let sibling =
                    |role: &str| app.with_file_name(format!(".{}.{role}", name.to_string_lossy()));
                Some(AppPaths {
                    installed: app.clone(),
                    staged: sibling("update"),
                    previous: sibling("previous"),
                })
            }
        };
        Ok(Self {
            staging: crate::data_dir()?.join(STAGING_DIRNAME),
            app,
        })
    }

    pub(crate) fn archive(&self) -> PathBuf {
        self.staging.join("archive")
    }

    pub(crate) fn staged(&self, tool: &str) -> PathBuf {
        self.staging.join("package").join(tool)
    }

    pub(crate) fn staged_app(&self) -> Option<&Path> {
        self.app.as_ref().map(|app| app.staged.as_path())
    }

    fn previous(&self, tool: &str) -> PathBuf {
        self.staging.join("previous").join(tool)
    }

    /// Where the update needs free space.
    pub(crate) fn directories(&self) -> impl Iterator<Item = &Path> {
        let app = self.app.as_ref().map(|app| app.installed.as_path());
        std::iter::once(self.staging.as_path()).chain(app)
    }

    /// Make room for a package. Only valid while no update is unfinished.
    pub(crate) fn start_over(&self) -> Result<(), InstallerError> {
        self.remove_all()
            .and_then(|()| fs::create_dir_all(self.staging.join("package")))
            .map_err(|error| failed("prepare the download", error))
    }

    /// Remove what a finished update leaves. Otherwise the next one does it.
    pub(crate) fn clean_up(&self) {
        let _ = self.remove_all();
    }

    fn remove_all(&self) -> io::Result<()> {
        remove_directory(&self.staging)?;
        if let Some(app) = &self.app {
            remove_directory(&app.staged)?;
            remove_directory(&app.previous)?;
        }
        Ok(())
    }

    /// Unpack the verified archive, leaving the installed files alone.
    pub(crate) fn unpack(&self) -> Result<(), InstallerError> {
        match &self.app {
            None => self.unpack_archive()?,
            Some(app) => self.unpack_image(app)?,
        }

        for tool in TOOLS {
            let staged = self.staged(tool);
            if !fs::symlink_metadata(&staged).is_ok_and(|file| file.is_file()) {
                return Err(failed("unpack the package", format!("it has no {tool}")));
            }
        }
        fs::remove_file(self.archive()).map_err(|error| failed("remove the archive", error))
    }

    /// The archive has one directory, named after the release.
    fn unpack_archive(&self) -> Result<(), InstallerError> {
        run(Command::new("tar")
            .arg("-xzf")
            .arg(self.archive())
            .arg("-C")
            .arg(self.staging.join("package"))
            .arg("--strip-components=1"))
        .map(drop)
    }

    fn unpack_image(&self, app: &AppPaths) -> Result<(), InstallerError> {
        let volume = self.staging.join("volume");
        fs::create_dir(&volume).map_err(|error| failed("open the disk image", error))?;
        run(Command::new("/usr/bin/hdiutil")
            .args(["attach", "-readonly", "-nobrowse", "-noautoopen", "-quiet"])
            .arg("-mountpoint")
            .arg(&volume)
            .arg(self.archive()))?;

        let copied = run(Command::new("/usr/bin/ditto")
            .arg(volume.join(APP_IN_IMAGE))
            .arg(&app.staged));
        let detached = run(Command::new("/usr/bin/hdiutil")
            .args(["detach", "-force", "-quiet"])
            .arg(&volume));
        copied.and(detached)?;

        for tool in TOOLS {
            let bundled = app.staged.join("Contents/MacOS").join(tool);
            fs::copy(&bundled, self.staged(tool))
                .map_err(|error| failed(&format!("read {tool} in the app"), error))?;
        }
        Ok(())
    }

    /// Copy the installed tools. The previous app is kept by renaming it.
    pub(crate) fn keep_previous(&self) -> Result<(), InstallerError> {
        let keep = || -> io::Result<()> {
            let installed = crate::data_bin_dir().map_err(io::Error::other)?;
            remove_directory(&self.staging.join("previous"))?;
            fs::create_dir(self.staging.join("previous"))?;
            for tool in TOOLS {
                let installed = installed.join(tool);
                if installed.exists() {
                    fs::copy(&installed, self.previous(tool))?;
                }
                reached();
            }
            Ok(())
        };
        keep().map_err(|error| failed("keep the previous tools", error))
    }

    /// Put every new file in place. The daemon goes last, so an interruption
    /// never leaves it beside older tools.
    pub(crate) fn install(&self) -> Result<(), InstallerError> {
        if let Some(app) = &self.app {
            app.install()
                .map_err(|error| failed("replace Vertebrae.app", error))?;
        }
        for tool in TOOLS {
            crate::install_binary(tool, &self.staged(tool))?;
            reached();
        }
        Ok(())
    }

    /// Put every previous file back.
    pub(crate) fn restore(&self) -> Result<(), InstallerError> {
        if let Some(app) = &self.app {
            app.restore()
                .map_err(|error| failed("restore Vertebrae.app", error))?;
        }
        for tool in TOOLS {
            let previous = self.previous(tool);
            if previous.exists() {
                crate::install_binary(tool, &previous)?;
            } else {
                crate::uninstall_binary(tool)?;
            }
            reached();
        }
        Ok(())
    }
}

impl AppPaths {
    fn install(&self) -> io::Result<()> {
        if !self.staged.exists() {
            return Ok(());
        }
        if !self.previous.exists() {
            fs::rename(&self.installed, &self.previous)?;
            reached();
        }
        fs::rename(&self.staged, &self.installed)?;
        reached();
        Ok(())
    }

    fn restore(&self) -> io::Result<()> {
        if !self.previous.exists() {
            return Ok(());
        }
        if self.installed.exists() {
            fs::rename(&self.installed, &self.staged)?;
            reached();
        }
        fs::rename(&self.previous, &self.installed)?;
        reached();
        Ok(())
    }
}

fn remove_directory(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        Ok(()) | Err(_) => Ok(()),
    }
}

/// Run a system tool and return what it printed.
pub(crate) fn run(command: &mut Command) -> Result<String, InstallerError> {
    let name = command.get_program().to_string_lossy().into_owned();
    let output = command
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| failed(&format!("run {name}"), error))?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(failed(
            &format!("run {name}"),
            format!("{} {reason}", output.status),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
