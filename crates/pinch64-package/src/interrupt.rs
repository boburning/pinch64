// SPDX-License-Identifier: GPL-3.0-or-later
//! Each CLI process runs one command. Catch the first interruption so a
//! native session can reap its child and a preview can report its saved ID.

use anyhow::{Result, ensure};
use signal_hook::{
    consts::{SIGINT, SIGTERM},
    flag,
};
use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicBool, Ordering},
};

pub(crate) static STOP: LazyLock<Arc<AtomicBool>> = LazyLock::new(Arc::default);

pub(crate) fn listen() -> Result<()> {
    for signal in [SIGINT, SIGTERM] {
        flag::register(signal, Arc::clone(&STOP))?;
    }
    Ok(())
}

pub(crate) fn pending() -> bool {
    STOP.load(Ordering::Relaxed)
}

pub(crate) fn check() -> Result<()> {
    ensure!(!pending(), "interrupted");
    Ok(())
}
