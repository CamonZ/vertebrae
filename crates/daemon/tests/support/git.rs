//! `git` for fixtures, apart from the repository and settings a hook runs in.

use std::path::Path;
use std::process::Command;

pub fn command(directory: &Path) -> Command {
    let mut command = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .current_dir(directory);
    command
}

pub fn git(directory: &Path, args: &[&str]) -> String {
    let output = command(directory).args(args).output().unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");

    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
