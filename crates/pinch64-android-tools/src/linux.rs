// SPDX-License-Identifier: GPL-3.0-or-later

use rustix::process::{Pid, Signal, kill_process_group};
use signal_hook::{
    consts::{SIGINT, SIGTERM},
    flag,
};
use std::{
    io,
    process::Child,
    sync::{Arc, atomic::AtomicBool},
};

/// Keep the caller alive to clean up its private build directories and
/// any device staging after a terminal interrupt or explicit cancellation.
pub fn cancellation() -> io::Result<Arc<AtomicBool>> {
    let stop = Arc::new(AtomicBool::new(false));
    for sig in [SIGINT, SIGTERM] {
        flag::register(sig, stop.clone())?;
    }
    Ok(stop)
}

/// Only call with a child in a new process group that we have not reaped.
pub fn terminate(child: &mut Child) -> io::Result<()> {
    if let Some(pid) = Pid::from_raw(child.id() as i32) {
        let _ = kill_process_group(pid, Signal::KILL);
    }
    let _ = child.kill();
    child.wait()?;
    Ok(())
}
