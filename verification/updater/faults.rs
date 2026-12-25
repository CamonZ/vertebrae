// Compiled only in a temporary copy of the installer crate.
use crate::error::InstallerError;
use crate::macos::parse_launchctl_list_output;
use crate::service::{ServiceRelaunch, relaunch_registered_service_with};
use std::io::Write;

#[test]
fn isolated_update_faults() -> std::io::Result<()> {
    let mut trace = std::fs::File::create("incident.jsonl")?;
    let raw = 19968;
    let row = format!("-\t{}\tcom.vertebrae.daemon", raw / 256);
    let status = parse_launchctl_list_output(&row);
    let crate::service::ServiceStatus::Loaded { last_exit_status } = status else {
        panic!("expected a registered agent");
    };
    assert_eq!(last_exit_status, 78);
    writeln!(trace, r#"{{"state":{{"raw":{raw},"polls":0}}}}"#)?;
    let mut polls = 0;
    for _ in 0..2 {
        let mut reads = 0;
        let mut kicks = 0;
        let result = relaunch_registered_service_with(
            || {
                reads += 1;
                Ok(parse_launchctl_list_output(&row))
            },
            || {
                kicks += 1;
                Ok(())
            },
            || {},
        );
        assert!(matches!(result, Err(InstallerError::ServiceHealth { .. })));
        assert_eq!(kicks, 1);
        polls += reads - 1;
        writeln!(
            trace,
            r#"{{"action":"Timeout","state":{{"polls":{polls}}}}}"#
        )?;
    }

    // Two independent open descriptions of a private inode simulate the owners.
    let detached = std::fs::File::create("daemon.lock")?;
    let managed = std::fs::File::open("daemon.lock")?;
    detached.try_lock()?;
    assert!(matches!(
        managed.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    writeln!(
        trace,
        r#"{{"action":"Register","state":{{"owner":"detached"}}}}"#
    )?;
    detached.unlock()?;
    writeln!(
        trace,
        r#"{{"action":"Shutdown","state":{{"owner":"free"}}}}"#
    )?;
    managed.try_lock()?;
    writeln!(
        trace,
        r#"{{"action":"Acquire","state":{{"owner":"managed"}}}}"#
    )?;

    // Exhaust every position of the first healthy observation, including timeout.
    for healthy_at in 1..=21 {
        let mut read = 0;
        let mut waits = 0;
        let result = relaunch_registered_service_with(
            || {
                let input = if read == healthy_at {
                    "42\t0\tcom.vertebrae.daemon"
                } else {
                    &row
                };
                read += 1;
                Ok(parse_launchctl_list_output(input))
            },
            || Ok(()),
            || waits += 1,
        );
        assert_eq!(waits, healthy_at.min(20) - 1);
        if healthy_at <= 20 {
            assert!(matches!(result, Ok(ServiceRelaunch::Restarted { pid: 42 })));
        } else {
            assert!(matches!(result, Err(InstallerError::ServiceHealth { .. })));
        }
    }
    Ok(())
}
