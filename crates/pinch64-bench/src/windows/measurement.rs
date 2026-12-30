// SPDX-License-Identifier: GPL-3.0-or-later

//! The five counter readings bracket observable UI transitions. Process
//! CPU time includes all player threads. It never bounds wall time.

use anyhow::{Result, ensure};
use serde::Serialize;

pub(super) trait Controls {
    type Button;
    fn button(&self, name: &str) -> Result<Self::Button>;
    fn focused(&self, action: &Self::Button) -> Result<()>;
    fn invoke(&self, button: Self::Button) -> Result<()>;
    fn counter(&self) -> Result<i64>;
    fn cpu_100ns(&self) -> Result<u64>;
    fn play(&self, seconds: u32) -> Result<()>;
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct Sample {
    pub qpc: [i64; 5],
    pub process_cpu_seconds: f64,
}

pub(super) fn measure(player: &impl Controls, frequency: i64, seconds: u32) -> Result<Sample> {
    ensure!(
        frequency > 0,
        "expected a high-resolution performance counter"
    );
    let resume = player.button("Resume")?;
    player.focused(&resume)?;
    let start = player.cpu_100ns()?;
    let resume_sent = player.counter()?;
    player.invoke(resume)?;
    let pause = player.button("Pause")?;
    let playing = player.counter()?;
    player.play(seconds)?;
    player.focused(&pause)?;
    let pause_sent = player.counter()?;
    player.invoke(pause)?;
    player.button("Resume")?;
    let paused = player.counter()?;
    let end = player.cpu_100ns()?;
    ensure!(end >= start, "process CPU time moved backwards");
    Ok(Sample {
        qpc: [frequency, resume_sent, playing, pause_sent, paused],
        process_cpu_seconds: (end - start) as f64 / 10_000_000.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Script {
        calls: RefCell<Vec<String>>,
        fail: usize,
    }
    impl Script {
        fn next(&self, label: &str) -> Result<usize> {
            let mut calls = self.calls.borrow_mut();
            calls.push(label.into());
            ensure!(self.fail != calls.len(), "injected failure");
            Ok(calls.len())
        }
    }
    impl Controls for Script {
        type Button = String;
        fn button(&self, name: &str) -> Result<Self::Button> {
            self.next(name)?;
            Ok(name.into())
        }
        fn focused(&self, _: &String) -> Result<()> {
            self.next("focus")?;
            Ok(())
        }
        fn invoke(&self, button: String) -> Result<()> {
            self.next(&format!("invoke {button}"))?;
            Ok(())
        }
        fn counter(&self) -> Result<i64> {
            Ok(self.next("qpc")? as i64 * 100)
        }
        fn cpu_100ns(&self) -> Result<u64> {
            Ok(self.next("cpu")? as u64 * 2_000_000)
        }
        fn play(&self, seconds: u32) -> Result<()> {
            self.next(&format!("{seconds}s"))?;
            Ok(())
        }
    }

    #[test]
    fn only_two_actions_are_invoked_and_cpu_never_substitutes_for_qpc() {
        let script = Script {
            calls: RefCell::default(),
            fail: 0,
        };
        let sample = measure(&script, 1_000_000, 15).unwrap();
        let order = [
            "Resume",
            "focus",
            "cpu",
            "qpc",
            "invoke Resume",
            "Pause",
            "qpc",
            "15s",
            "focus",
            "qpc",
            "invoke Pause",
            "Resume",
            "qpc",
            "cpu",
        ];
        assert_eq!(*script.calls.borrow(), order);
        assert_eq!(
            serde_json::to_value(sample).unwrap(),
            serde_json::json!({
                "Qpc":[1_000_000,400,700,1000,1300],"ProcessCpuSeconds":2.2
            })
        );
        for fail in 1..=order.len() {
            let script = Script {
                calls: RefCell::default(),
                fail,
            };
            assert!(measure(&script, 1_000_000, 15).is_err());
            assert_eq!(*script.calls.borrow(), order[..fail]);
        }
    }
}
