//! Measures the machine with what the operating system offers every user.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use vertebrae_sacrum_client::ResourceAmounts;
use vertebrae_sacrum_client::resources::{CPU_CORES, DISK_MIB, MEMORY_MIB, accelerator};

const KIB_PER_MIB: u64 = 1024;
const BYTES_PER_MIB: u64 = 1024 * KIB_PER_MIB;

pub(super) fn measure(checkouts: &[PathBuf]) -> io::Result<ResourceAmounts> {
    let memory = match std::env::consts::OS {
        "macos" => macos_available_memory()?,
        "linux" => linux_available_memory(Path::new("/"))?,
        os => return Err(io::Error::other(format!("not supported on {os}"))),
    };
    // Respects CPU affinity and the CPU quota of a container.
    let cores = std::thread::available_parallelism()?.get();

    let mut amounts = ResourceAmounts::from([
        (CPU_CORES.into(), cores as u64),
        (MEMORY_MIB.into(), memory),
    ]);
    if let Some(disk) = checkouts.iter().filter_map(|path| free_disk(path)).min() {
        amounts.insert(DISK_MIB.into(), disk);
    }
    if let Some(gpus) = nvidia_gpus(Path::new("/")) {
        amounts.insert(accelerator("cuda"), gpus);
    }
    Ok(amounts)
}

/// Free space where `path` is, or would be created.
pub(super) fn free_disk(path: &Path) -> Option<u64> {
    path.ancestors()
        .find_map(|path| fs2::available_space(path).ok())
        .map(|bytes| bytes / BYTES_PER_MIB)
}

fn macos_available_memory() -> io::Result<u64> {
    let output = Command::new("/usr/bin/vm_stat").output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!("vm_stat: {}", output.status)));
    }

    parse_vm_stat(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| io::Error::other("vm_stat printed something unknown"))
}

/// Counts what is free or a copy of something on disk. Other inactive pages
/// would first have to be compressed or swapped out.
fn parse_vm_stat(output: &str) -> Option<u64> {
    let page_size: u64 = output
        .split_once("page size of ")?
        .1
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let pages = ["Pages free", "Pages purgeable", "File-backed pages"]
        .into_iter()
        .map(|name| {
            field(output, name)?
                .trim_end_matches('.')
                .parse::<u64>()
                .ok()
        })
        .sum::<Option<u64>>()?;

    Some(pages.checked_mul(page_size)? / BYTES_PER_MIB)
}

/// The least that the machine and each of this process's control groups have
/// left, in the file system at `root`.
fn linux_available_memory(root: &Path) -> io::Result<u64> {
    let meminfo = std::fs::read_to_string(root.join("proc/meminfo"))?;
    let machine = field(&meminfo, "MemAvailable")
        .and_then(|value| value.strip_suffix(" kB")?.parse::<u64>().ok())
        .ok_or_else(|| io::Error::other("/proc/meminfo has no MemAvailable"))?
        / KIB_PER_MIB;

    // Only version 2 has one hierarchy, listed with the ID 0.
    let groups = std::fs::read_to_string(root.join("proc/self/cgroup")).unwrap_or_default();
    let group = groups.lines().find_map(|line| line.strip_prefix("0::/"));
    let limited = group
        .into_iter()
        .flat_map(|group| Path::new(group).ancestors())
        .filter_map(|group| cgroup_available_memory(&root.join("sys/fs/cgroup").join(group)));

    Ok(limited.fold(machine, u64::min))
}

/// `None` without a memory limit.
fn cgroup_available_memory(group: &Path) -> Option<u64> {
    let read = |name| std::fs::read_to_string(group.join(name)).ok();
    let number = |text: &str| text.trim().parse::<u64>().ok();

    let limit = number(&read("memory.max")?)?;
    let used = number(&read("memory.current")?)?;
    let cache = read("memory.stat")
        .and_then(|stat| {
            number(
                stat.lines()
                    .find_map(|it| it.strip_prefix("inactive_file "))?,
            )
        })
        .unwrap_or(0);

    Some(limit.saturating_sub(used.saturating_sub(cache)) / BYTES_PER_MIB)
}

/// The driver lists each GPU as a directory. `None` without a driver.
fn nvidia_gpus(root: &Path) -> Option<u64> {
    let gpus = std::fs::read_dir(root.join("proc/driver/nvidia/gpus")).ok()?;
    Some(gpus.flatten().count() as u64)
}

/// The value after `name:` at the start of a line.
fn field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
        .map(str::trim)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (name, content) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
    }

    #[test]
    fn macos_memory_counts_free_purgeable_and_file_backed_pages() {
        let output = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\n\
            Pages free:                                     6400.\n\
            Pages active:                                 569254.\n\
            Pages inactive:                               567367.\n\
            Pages purgeable:                                  64.\n\
            \"Translation faults\":                    70689021938.\n\
            File-backed pages:                             12800.\n\
            Anonymous pages:                              715332.\n";

        assert_eq!(parse_vm_stat(output), Some(100 + 1 + 200));
        assert_eq!(parse_vm_stat(&output.replace("File-backed", "Other")), None);
        assert_eq!(parse_vm_stat(""), None);
    }

    #[test]
    fn linux_memory_is_what_the_tightest_control_group_leaves() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        assert!(linux_available_memory(root).is_err());

        write(
            root,
            &[(
                "proc/meminfo",
                "MemTotal:       65536000 kB\nMemAvailable:   10240000 kB\n",
            )],
        );
        assert_eq!(linux_available_memory(root).unwrap(), 10_000);

        let mib = |amount: u64| (amount * BYTES_PER_MIB).to_string();
        write(
            root,
            &[
                ("proc/self/cgroup", "1:memory:/old\n0::/outer/inner\n"),
                ("sys/fs/cgroup/outer/inner/memory.max", "max\n"),
                ("sys/fs/cgroup/outer/inner/memory.current", &mib(900)),
                ("sys/fs/cgroup/outer/memory.max", &mib(1000)),
                ("sys/fs/cgroup/outer/memory.current", &mib(900)),
                (
                    "sys/fs/cgroup/outer/memory.stat",
                    &format!("anon 1\ninactive_file {}\n", mib(300)),
                ),
            ],
        );
        assert_eq!(linux_available_memory(root).unwrap(), 400);

        write(root, &[("sys/fs/cgroup/outer/memory.current", &mib(2000))]);
        assert_eq!(linux_available_memory(root).unwrap(), 0);
    }

    #[test]
    fn gpus_are_reported_only_with_a_driver() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(nvidia_gpus(root.path()), None);

        let gpu = |bus| format!("proc/driver/nvidia/gpus/0000:{bus}:00.0/information");
        write(root.path(), &[(&gpu("01"), ""), (&gpu("41"), "")]);
        assert_eq!(nvidia_gpus(root.path()), Some(2));
    }

    #[test]
    fn disk_space_is_known_before_a_worktree_exists() {
        let root = tempfile::tempdir().unwrap();

        assert!(free_disk(root.path()).is_some());
        assert!(free_disk(&root.path().join("not/yet")).is_some());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn this_machine_can_be_measured() {
        let root = tempfile::tempdir().unwrap();

        let amounts = measure(&[root.path().to_owned()]).unwrap();

        assert!(amounts[CPU_CORES] > 0);
        assert!(amounts[MEMORY_MIB] > 0);
        assert!(amounts.contains_key(DISK_MIB));
        assert!(!measure(&[]).unwrap().contains_key(DISK_MIB));
    }
}
