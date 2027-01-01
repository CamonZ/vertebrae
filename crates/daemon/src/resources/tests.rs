use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;

use hegel::{TestCase, generators as gs};

use super::*;

const NO_LIMITS: ResourceLimits = ResourceLimits {
    cpu_cores: None,
    memory_mib: None,
    disk_mib: None,
    accelerators: BTreeMap::new(),
};

fn amounts(entries: &[(&str, u64)]) -> ResourceAmounts {
    entries
        .iter()
        .map(|(name, amount)| ((*name).to_owned(), *amount))
        .collect()
}

/// A machine the test controls, which counts how often it is measured.
#[derive(Default)]
struct Machine {
    memory: AtomicU64,
    broken: AtomicU64,
    probes: AtomicUsize,
}

impl Machine {
    fn monitor(self: &Arc<Self>) -> ResourceMonitor {
        let machine = Arc::clone(self);
        ResourceMonitor::new(move |_| {
            machine.probes.fetch_add(1, Ordering::SeqCst);
            if machine.broken.load(Ordering::SeqCst) == 1 {
                return Err(io::Error::other("broken"));
            }
            Ok(amounts(&[
                (CPU_CORES, 4),
                (MEMORY_MIB, machine.memory.load(Ordering::SeqCst)),
                (DISK_MIB, 50),
                ("accelerator:cuda", 2),
            ]))
        })
    }

    fn probes(&self) -> usize {
        self.probes.load(Ordering::SeqCst)
    }
}

fn paused_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap()
}

/// Compares generated dispatches, endings, pressure, failed measurements and
/// passing time with a model that recomputes everything from the live steps.
#[hegel::test(test_cases = 300)]
fn steps_start_only_within_a_fresh_sample(tc: TestCase) {
    paused_runtime().block_on(async {
        let machine = Arc::new(Machine::default());
        let monitor = machine.monitor();
        let limit = tc.draw(gs::integers::<u64>().max_value(12));
        let limits = ResourceLimits {
            memory_mib: Some(limit),
            ..NO_LIMITS
        };
        let size = |max: u64| tc.draw(gs::integers::<u64>().max_value(max));

        let mut running: Vec<(u64, u64, Reservation)> = Vec::new();
        // When the model last measured, and the memory it saw.
        let mut sampled: Option<(u64, Option<u64>)> = None;
        let mut now = 0;
        let mut probes = 0;

        for _ in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(25)) {
            match size(9) {
                0..=4 => {
                    let (cores, memory) = (size(3), size(8));
                    let request = [(CPU_CORES, cores), (MEMORY_MIB, memory)];
                    let request: Vec<_> = request.into_iter().filter(|it| it.1 > 0).collect();

                    let free = if request.is_empty() {
                        Some(u64::MAX)
                    } else {
                        if sampled.is_none_or(|(at, _)| now - at >= 5) {
                            let broken = machine.broken.load(Ordering::SeqCst) == 1;
                            let memory = machine.memory.load(Ordering::SeqCst);
                            sampled = Some((now, (!broken).then_some(memory)));
                            probes += 1;
                        }
                        sampled.unwrap().1.map(|memory| memory.min(limit))
                    };
                    let cores_used: u64 = running.iter().map(|it| it.0).sum();
                    let memory_used: u64 = running.iter().map(|it| it.1).sum();
                    let fits = free.is_some_and(|free| {
                        (cores == 0 || cores_used + cores <= 4)
                            && (memory == 0 || memory_used + memory <= free)
                    });

                    let result = monitor
                        .reserve(amounts(&request), Path::new("/"), Some(&limits))
                        .await;

                    match result {
                        Ok(reservation) => {
                            assert!(fits, "{request:?} of {free:?}");
                            running.push((cores, memory, reservation));
                        }
                        Err(shortage) => {
                            assert!(!fits, "{request:?} of {free:?}: {shortage}");
                            assert_eq!(shortage.contended, !running.is_empty());
                            assert_eq!(shortage.kind == ShortageKind::Unknown, free.is_none());
                        }
                    }
                }
                5 | 6 if !running.is_empty() => {
                    let index = tc.draw(gs::integers::<usize>().max_value(running.len() - 1));
                    drop(running.swap_remove(index));
                }
                5..=7 => machine.memory.store(size(16), Ordering::SeqCst),
                8 => {
                    let broken = u64::from(tc.draw(gs::booleans()));
                    machine.broken.store(broken, Ordering::SeqCst);
                }
                _ => {
                    let seconds = size(6);
                    tokio::time::advance(Duration::from_secs(seconds)).await;
                    now += seconds;
                }
            }

            assert_eq!(machine.probes(), probes);
            assert_eq!(lock(&monitor.reserved).steps, running.len());
        }

        drop(running);
        let reserved = lock(&monitor.reserved);
        assert!(reserved.amounts.values().all(|amount| *amount == 0));
    });
}

/// Projects dispatch in parallel. The check and the reservation are one step,
/// and all dispatches share one measurement.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn competing_dispatches_share_the_machine_and_its_sample() {
    for _ in 0..50 {
        let machine = Arc::new(Machine::default());
        machine.memory.store(10, Ordering::SeqCst);
        let monitor = Arc::new(machine.monitor());
        let barrier = Arc::new(tokio::sync::Barrier::new(16));

        let dispatches = (0..16).map(|_| {
            let (monitor, barrier) = (Arc::clone(&monitor), Arc::clone(&barrier));
            tokio::spawn(async move {
                barrier.wait().await;
                let request = amounts(&[(MEMORY_MIB, 3)]);
                monitor
                    .reserve(request, Path::new("/"), Some(&NO_LIMITS))
                    .await
                    .ok()
            })
        });
        let started = futures::future::join_all(dispatches).await;

        let started: Vec<_> = started.into_iter().filter_map(Result::unwrap).collect();
        assert_eq!(started.len(), 3);
        assert_eq!(machine.probes(), 1);
    }
}

/// A probe that hangs, for example on a dead network volume, is reported as
/// missing and is not joined by others. Its late result is not used.
#[tokio::test]
async fn a_hanging_measurement_is_missing_and_runs_alone() {
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let machine = Arc::new(Machine::default());
    let probes = Arc::clone(&machine);
    let monitor = ResourceMonitor::new(move |_| {
        if probes.probes.fetch_add(1, Ordering::SeqCst) == 0 {
            let _ = lock(&released).recv();
            return Ok(amounts(&[(CPU_CORES, 99), (MEMORY_MIB, 99)]));
        }
        Ok(amounts(&[(CPU_CORES, 1), (MEMORY_MIB, 1)]))
    });
    let expire = || async {
        let mut sampling = monitor.sampling.lock().await;
        sampling.last = None;
    };

    assert_eq!(monitor.sample().await, None);
    expire().await;
    assert_eq!(monitor.sample().await, None);
    assert_eq!(machine.probes(), 1);

    release.send(()).unwrap();
    let ended = async {
        let running = || async {
            let sampling = monitor.sampling.lock().await;
            sampling
                .running
                .as_ref()
                .is_some_and(|it| !it.is_finished())
        };
        while running().await {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), ended)
        .await
        .expect("the released measurement never ended");
    expire().await;
    assert_eq!(monitor.sample().await.unwrap()[CPU_CORES], 1);
}

#[tokio::test]
async fn the_report_follows_sacrums_contract() {
    let machine = Arc::new(Machine::default());
    machine.memory.store(9000, Ordering::SeqCst);
    let limits = ResourceLimits {
        cpu_cores: Some(3),
        ..NO_LIMITS
    };

    let report = machine.monitor().report(Some(&limits)).await.unwrap();

    assert_eq!(
        serde_json::to_value(report).unwrap(),
        serde_json::json!({
            "version": 1,
            "cpu_cores": 3,
            "available_memory_mib": 9000,
            "free_disk_mib": 50,
            "accelerators": {"cuda": 2},
        })
    );

    let without = |missing: &'static str| {
        ResourceMonitor::new(move |_| {
            let mut all = amounts(&[(CPU_CORES, 1), (MEMORY_MIB, 2), (DISK_MIB, 3)]);
            all.remove(missing);
            Ok(all)
        })
    };
    let report = without("accelerator:cuda").report(Some(&NO_LIMITS)).await;
    let report = serde_json::to_value(report.unwrap()).unwrap();
    assert!(report.get("accelerators").is_none());
    for missing in [CPU_CORES, MEMORY_MIB, DISK_MIB] {
        assert_eq!(without(missing).report(Some(&NO_LIMITS)).await, None);
    }

    assert_eq!(machine.monitor().report(None).await, None);
    machine.broken.store(1, Ordering::SeqCst);
    assert_eq!(machine.monitor().report(Some(&limits)).await, None);
}

#[tokio::test]
async fn disk_is_measured_where_the_step_works() {
    let machine = Arc::new(Machine::default());
    let monitor = machine.monitor();
    let workspace = tempfile::tempdir().unwrap();
    let reserve = |amount, limits: Option<ResourceLimits>| {
        let (monitor, workspace) = (&monitor, workspace.path());
        async move {
            let request = amounts(&[(DISK_MIB, amount)]);
            monitor.reserve(request, workspace, limits.as_ref()).await
        }
    };
    let limited = |mib| {
        Some(ResourceLimits {
            disk_mib: Some(mib),
            ..NO_LIMITS
        })
    };

    assert!(reserve(u64::MAX, Some(NO_LIMITS)).await.is_err());
    assert!(reserve(2, limited(1)).await.is_err());
    assert!(reserve(1, None).await.is_err(), "limits are unreadable");
    let _held = reserve(1, limited(1)).await.ok().unwrap();
    assert!(reserve(1, limited(1)).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn only_time_without_other_steps_counts_against_patience() {
    let shortage = |contended| Shortage {
        kind: ShortageKind::Unknown,
        contended,
    };
    let mut waiting = WaitingSteps::default();
    let almost = PATIENCE - Duration::from_secs(1);

    assert!(!waiting.wait("step", &shortage(false)));
    tokio::time::advance(almost).await;
    assert!(!waiting.wait("step", &shortage(false)));
    assert!(!waiting.wait("step", &shortage(true)));
    tokio::time::advance(PATIENCE).await;
    assert!(!waiting.wait("step", &shortage(true)));
    tokio::time::advance(almost).await;
    assert!(!waiting.wait("step", &shortage(false)));
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(waiting.wait("step", &shortage(false)));

    waiting.forget("step");
    assert!(!waiting.wait("step", &shortage(false)));
}

#[tokio::test]
async fn a_pause_needs_every_step_to_end_and_steps_wait_it_out() {
    let monitor = Arc::new(Machine::default()).monitor();
    let reserve = || monitor.reserve(ResourceAmounts::new(), Path::new("."), None);

    let step = reserve().await.ok().unwrap();
    assert!(monitor.pause_if_idle().is_none());
    drop(step);

    let pause = monitor.pause_if_idle().unwrap();
    assert!(monitor.pause_if_idle().is_none());
    let shortage = reserve().await.err().unwrap();
    assert!(shortage.contended, "a pause must never make a step give up");
    drop(pause);
    assert!(reserve().await.is_ok());
}
