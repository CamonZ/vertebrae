use rustix::time::{clock_gettime, ClockId};
use std::time::Duration;

/// The CPU time this thread has used. Unlike wall time, it stands still while
/// other work keeps the thread off the CPU.
pub fn cpu_time() -> Duration {
    clock_gettime(ClockId::ThreadCPUTime).try_into().unwrap()
}
