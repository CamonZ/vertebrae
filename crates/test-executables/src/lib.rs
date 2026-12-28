#![cfg(unix)]
//! Stand-in executables for tests. Use this crate only as a dev-dependency.

use std::{
    fs, io,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

const LAUNCHER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/launcher.sh");

/// Creates `dir/name`, an executable that runs `script`, and returns its path.
///
/// `script` runs with `/bin/sh` unless its first line names another
/// interpreter. It is stored in `dir/name.script`.
///
/// Tests must not write a file and then execute it. A child forked by a
/// parallel test inherits any open write handle until it execs, and Linux
/// fails to execute that file meanwhile with ETXTBSY. Closing the handle first
/// or renaming the file does not help. So `dir/name` links to a checked-in
/// launcher, and the script written here is only ever read.
pub fn fake_executable(dir: &Path, name: &str, script: &str) -> io::Result<PathBuf> {
    let path = dir.join(name);
    fs::write(dir.join(format!("{name}.script")), script)?;
    symlink(fs::canonicalize(LAUNCHER)?, &path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::{
        fs::OpenOptions,
        process::{Command, Stdio},
        sync::Barrier,
    };

    use super::*;

    fn stdout(path: &Path) -> String {
        let output = Command::new(path).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn launches_while_the_files_it_wrote_are_open_for_writing() {
        let dir = tempfile::tempdir().unwrap();
        let shell = fake_executable(dir.path(), "shell", "echo ready").unwrap();
        let other = fake_executable(dir.path(), "other", "#!/usr/bin/env cat\nready\n").unwrap();
        // Stands in for the handles a parallel test's forked child inherits.
        let writers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_type().unwrap().is_file())
            .map(|entry| OpenOptions::new().append(true).open(entry.path()).unwrap())
            .collect();
        assert_eq!(writers.len(), 2);

        assert_eq!(stdout(&shell), "ready\n");
        assert_eq!(stdout(&other), "#!/usr/bin/env cat\nready\n");
    }

    #[test]
    fn the_script_gets_the_arguments_input_and_pid_and_sets_the_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let path = fake_executable(
            dir.path(),
            "tool",
            "#!/bin/sh\ncat\nprintf '%s|' \"$0\" \"$$\" \"$#\" \"$@\"\nexit 7\n",
        )
        .unwrap();
        fs::write(dir.path().join("input"), "typed\n").unwrap();

        let child = Command::new(&path)
            .args(["two words", ""])
            .stdin(fs::File::open(dir.path().join("input")).unwrap())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        let output = child.wait_with_output().unwrap();

        assert_eq!(output.status.code(), Some(7));
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("typed\n{}|{pid}|2|two words||", path.display())
        );
    }

    #[test]
    fn executables_created_and_launched_in_parallel_each_run_their_own_script() {
        const THREADS: usize = 8;
        const LAUNCHES: usize = 25;
        let start = Barrier::new(THREADS);
        std::thread::scope(|scope| {
            for thread in 0..THREADS {
                let start = &start;
                scope.spawn(move || {
                    let dir = tempfile::tempdir().unwrap();
                    start.wait();
                    for launch in 0..LAUNCHES {
                        let name = format!("tool-{launch}");
                        let script = format!("echo {thread}-{launch}");
                        let path = fake_executable(dir.path(), &name, &script).unwrap();
                        assert_eq!(stdout(&path), format!("{thread}-{launch}\n"));
                    }
                });
            }
        });
    }
}
