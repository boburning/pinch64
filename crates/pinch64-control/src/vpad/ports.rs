// SPDX-License-Identifier: GPL-3.0-or-later

//! Four OS devices can be discovered in any order. Identify each by its
//! node, verify the assignment with an isolated press, then rotate inputs.

use super::{
    DesktopOptions, active,
    desktop::Desktop,
    device::*,
    feedback::{playback, summarize},
    finish, stick,
};
use crate::process::private_directory;
use anyhow::{Context, Result, ensure};
use clap::Args;
use pinch64_control::{Deadline, Session};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{self, ExitCode},
    sync::atomic::AtomicBool,
    time::Duration,
};

#[derive(Args)]
pub struct Options {
    #[command(flatten)]
    desktop: DesktopOptions,
    /// Cartridge whose guest runs the selected Rumble Pak motor.
    #[arg(long)]
    image: PathBuf,
    /// Controller whose motor the cartridge runs.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=4))]
    rumble_port: u8,
}

#[derive(Clone, Copy)]
struct Player {
    changes: Changes,
    buttons: &'static [&'static str],
    axes: [i32; 6],
    n64: (u16, i8, i8),
}

// xpad layout and the desktop guide's gamepad table.
const PLAYERS: [Player; 4] = [
    Player {
        changes: &[(A, 1), (ABS_X, stick(64)), (ABS_Y, -stick(32))],
        buttons: &["south"],
        axes: [stick(64), -stick(32), 0, 0, 0, 0],
        n64: (0x8000, 64, 32),
    },
    Player {
        changes: &[(X, 1), (ABS_Z, 255)],
        buttons: &["west"],
        axes: [0, 0, 0, 0, 32767, 0],
        n64: (0x6000, 0, 0),
    },
    Player {
        changes: &[(HAT_Y, -1), (ABS_RX, 32767)],
        buttons: &["dpad_up"],
        axes: [0, 0, 32767, 0, 0, 0],
        n64: (0x0801, 0, 0),
    },
    Player {
        changes: &[(START, 1), (TR, 1), (ABS_X, stick(-100))],
        buttons: &["start", "right_shoulder"],
        axes: [stick(-100), 0, 0, 0, 0, 0],
        n64: (0x1010, -100, 0),
    },
];

fn held(sdl: &Value, name: &str) -> bool {
    sdl["buttons"]
        .as_array()
        .is_some_and(|buttons| buttons.iter().any(|b| b == name))
}

impl Player {
    fn matches(self, sdl: &Value) -> bool {
        let axes = [
            "left_x",
            "left_y",
            "right_x",
            "right_y",
            "left_trigger",
            "right_trigger",
        ];
        sdl["buttons"]
            .as_array()
            .is_some_and(|buttons| buttons.len() == self.buttons.len())
            && self.buttons.iter().all(|b| held(sdl, b))
            && axes.into_iter().zip(self.axes).all(|(axis, want)| {
                sdl[axis]
                    .as_i64()
                    .is_some_and(|raw| raw.abs_diff(i64::from(want)) <= 1)
            })
    }

    fn state(self) -> Value {
        let (buttons, x, y) = self.n64;
        json!({"buttons":format!("0x{buttons:04x}"),"x":x,"y":y})
    }
}

fn published<P: Gamepad>(
    pads: &mut Vec<P>,
    report: &mut Value,
    stop: &AtomicBool,
) -> Result<String> {
    active(stop)?;
    let index = pads.len() + 1;
    let name = format!("{NAME} {}-{index}", process::id());
    let pad = P::open(name.clone())?;
    pads.push(pad);
    let node = pads.last().unwrap().event_node(stop);
    report["pads"][name] = json!(node.as_ref().ok());
    if node.is_err() {
        report["checks"][format!("pad {index} published as an event node")] = json!(false);
    }
    node
}

/// Return the port index for each pad, only for a complete bijection.
fn assignment(ports: &[Value], nodes: &[String]) -> Option<[usize; 4]> {
    if ports.len() != 4 || nodes.len() != 4 {
        return None;
    }
    let mut order = [0; 4];
    for (i, node) in nodes.iter().enumerate() {
        let index = ports.iter().position(|p| p["path"] == node.as_str())?;
        if order[..i].contains(&index) {
            return None;
        }
        order[i] = index;
    }
    Some(order)
}

struct Driver<'a> {
    session: Session,
    report: &'a mut Value,
    stop: &'a AtomicBool,
    timeout: Duration,
    field: usize,
}

impl Driver<'_> {
    fn until(&mut self, what: &str, condition: impl FnMut(&[Value]) -> bool) -> Result<()> {
        let result = self.poll(condition);
        if result.is_err() {
            self.report["checks"][what] = json!(false);
        }
        result.with_context(|| what.to_owned())
    }

    fn poll(&mut self, mut condition: impl FnMut(&[Value]) -> bool) -> Result<()> {
        let deadline = Deadline::after(self.timeout)?.cancellable(self.stop);
        loop {
            let observed = self.session.send_until(json!({"op":"observe"}), deadline)?;
            ensure!(
                observed["session"] == self.session.hello["session"]
                    && observed["field"] == self.field
                    && observed["timeline"] == 0,
                "inconsistent port observation"
            );
            let ports = observed["ports"]
                .as_array()
                .filter(|v| v.len() == 4)
                .context("missing port observations")?;
            ensure!(
                ports.iter().enumerate().all(|(i, p)| p["port"] == i + 1),
                "misordered port observations"
            );
            if condition(ports) {
                return Ok(());
            }
            deadline.pause(Duration::from_millis(20))?;
        }
    }

    fn step(&mut self, n: usize) -> Result<Value> {
        let deadline = Deadline::after(self.timeout)?.cancellable(self.stop);
        let step = self
            .session
            .send_until(json!({"op":"step","fields":n}), deadline)?;
        let fields = step["fields"].as_array().context("missing fields")?;
        ensure!(
            step["stop"] == "fields"
                && step["ran"] == n
                && fields.len() == n
                && step["next_field"] == self.field + n
                && fields
                    .iter()
                    .enumerate()
                    .all(|(i, f)| f["field"] == self.field + i
                        && f["timeline"] == 0
                        && f["outcome"] == "field"
                        && f["ports"].as_array().is_some_and(|p| p.len() == 4)),
            "incomplete field step"
        );
        self.field += n;
        Ok(fields[0].clone())
    }

    fn inputs(&mut self, pads: &mut [impl Gamepad], nodes: &[String]) -> Result<[usize; 4]> {
        let opened = "SDL opened the four pads, each on its own port";
        let mut order = None;
        self.until(opened, |ports| {
            order = assignment(ports, nodes);
            order.is_some()
        })?;
        let order = order.unwrap();
        self.report["checks"][opened] = json!(true);
        for (pad, port) in pads.iter_mut().zip(order) {
            self.report["ports"][pad.name()] = json!(port + 1);
            pad.set(&[(B, 1)])?;
            self.until(&format!("{} reads only on its port", pad.name()), |ports| {
                ports
                    .iter()
                    .enumerate()
                    .all(|(i, p)| held(&p["sdl"], "east") == (i == port))
            })?;
            pad.set(&[])?;
        }
        self.report["checks"]["each pad reads only on its port"] = json!(true);

        self.report["rounds"] = json!([]);
        let mut correct = true;
        for shift in 0..4 {
            let wanted = [0, 1, 2, 3].map(|i| PLAYERS[(i + shift) % 4]);
            for (pad, port) in pads.iter_mut().zip(order) {
                pad.set(wanted[port].changes)?;
            }
            self.until(
                &format!("round {}: SDL read every pad's state", shift + 1),
                |ports| ports.iter().zip(wanted).all(|(p, w)| w.matches(&p["sdl"])),
            )?;
            let field = self.step(1)?;
            let expected = json!(wanted.map(Player::state));
            correct &= field["ports"] == expected;
            self.report["rounds"].as_array_mut().unwrap().push(json!({
                "field": field["field"], "ports":field["ports"], "expected":expected,
            }));
        }
        self.report["checks"]["every port received its own player's state in every round"] =
            json!(correct);
        Ok(order)
    }

    fn rumble(&mut self, motor: usize, target: &impl Gamepad) -> Result<()> {
        self.step(30)?;
        // Preserve the last motor evidence even when SDL chose the wrong pad.
        let mut motors = Vec::new();
        let result = self.until(
            &format!("the adapter asked port {}'s pad to vibrate", motor + 1),
            |ports| {
                motors = ports.iter().map(|p| p["rumble"].clone()).collect();
                motors[motor]["on"] == true
            },
        );
        self.report["rumble"] = json!(motors);
        result?;
        self.report["checks"]["only the selected port requested rumble"] = json!(
            motors
                .iter()
                .enumerate()
                .all(|(i, r)| r["on"] == (i == motor) && r["refused"] == false)
        );
        let vibrating = format!("the Rumble Pak vibrates the pad on port {}", motor + 1);
        self.report["checks"][&vibrating] = json!(false);
        let deadline = Deadline::after(self.timeout)?.cancellable(self.stop);
        while !target.played() {
            deadline
                .pause(Duration::from_millis(20))
                .with_context(|| vibrating.clone())?;
        }
        self.report["checks"][&vibrating] = json!(true);
        Ok(())
    }

    fn hotplug(
        &mut self,
        pads: &mut Vec<impl Gamepad>,
        order: [usize; 4],
        motor: usize,
    ) -> Result<()> {
        // Keep the motor pad attached. Port 1 has a keyboard fallback.
        let swap = if motor == 1 { 2 } else { 1 };
        let removed = &mut pads[order.iter().position(|&p| p == swap).unwrap()];
        let name = removed.name().to_owned();
        removed.set(&[(A, 1)])?;
        self.until(
            &format!("port {} reads the held button", swap + 1),
            |ports| held(&ports[swap]["sdl"], "south"),
        )?;
        removed.close()?;
        self.until("SDL removed the unplugged pad", |ports| {
            ports[swap].get("path") == Some(&Value::Null)
        })?;
        let empty = self.step(1)?["ports"][swap].is_null();
        self.report["checks"]["an unplugged port is empty"] = json!(empty);
        let node = published(pads, self.report, self.stop)?;
        self.until(&format!("the new pad took port {}", swap + 1), |ports| {
            ports[swap]["path"] == node
        })?;
        self.report["ports"][name] = Value::Null;
        self.report["ports"][pads.last().unwrap().name()] = json!(swap + 1);
        let neutral = self.step(1)?["ports"][swap] == json!({"buttons":"0x0000","x":0,"y":0});
        self.report["checks"]["a new pad is connected and neutral"] = json!(neutral);
        Ok(())
    }
}

impl Options {
    pub fn run(self, stop: &AtomicBool) -> Result<ExitCode> {
        fs::create_dir_all(&self.desktop.out)?;
        let mut report = json!({"checks":{},"pads":{},"ports":{},"rumble_port":self.rumble_port});
        let mut pads = Vec::new();
        let mut desktop = None;
        // A fresh private endpoint avoids removing a stale file owned by
        // another run. Keep it until our child has stopped.
        let profile = private_directory(&self.desktop.out)?;
        let outcome = self.drive(
            &mut report,
            &mut pads,
            &mut desktop,
            &profile.path().join("session"),
            stop,
        );
        let mut errors = Vec::new();
        if let Some(mut app) = desktop {
            if let Err(e) = app.finish(self.desktop.timeout) {
                errors.push(format!("{e:#}"));
            }
            match app.lines() {
                Ok(lines) => report["stderr"] = json!(lines),
                Err(e) => errors.push(format!("{e:#}")),
            }
        }
        if let Err(e) = profile.close() {
            errors.push(e.to_string());
        }
        report["force feedback"] = json!({});
        for pad in &mut pads {
            if let Err(e) = pad.close() {
                errors.push(format!("{e:#}"));
            }
            if let Some(error) = &pad.error {
                report["force-feedback thread errors"][&pad.name] = json!(error);
                report["checks"]["force-feedback threads healthy"] = json!(false);
            }
            report["force feedback"][&pad.name] = summarize(&pad.feedback().log);
        }
        if !errors.is_empty() {
            report["cleanup errors"] = json!(errors);
            report["checks"]["session and device cleanup"] = json!(false);
        }
        match outcome {
            Ok(target) => {
                let stopped = playback(&pads[target].feedback().log).stopped_through_sdl;
                let quiet = pads
                    .iter()
                    .enumerate()
                    .all(|(i, pad)| i == target || pad.feedback().log.is_empty());
                report["checks"]
                    [format!("port {}'s pad was stopped through SDL", self.rumble_port)] =
                    json!(stopped);
                report["checks"]["no other pad was asked to vibrate"] = json!(quiet);
            }
            Err(error) => {
                report["error"] = json!(format!("{error:#}"));
                report["checks"]["completed"] = json!(false);
            }
        }
        finish(
            &self.desktop.out.join("ports-report.json"),
            report,
            &["ports"],
        )
    }

    fn drive(
        &self,
        report: &mut Value,
        pads: &mut Vec<Pad>,
        desktop: &mut Option<Desktop>,
        endpoint: &Path,
        stop: &AtomicBool,
    ) -> Result<usize> {
        let mut nodes = vec![];
        for _ in 0..4 {
            nodes.push(published(pads, report, stop)?);
        }
        report["checks"]["four pads published as event nodes"] = json!(true);
        let timeout = self.desktop.timeout;
        let motor = usize::from(self.rumble_port) - 1;
        let mut cmd = self.desktop.command();
        cmd.arg("--cartridge");
        if motor == 0 {
            cmd.arg("--rumble-pak");
        } else {
            cmd.arg("--port-rumble-pak")
                .arg(self.rumble_port.to_string());
        }
        cmd.arg("--control")
            .arg(endpoint)
            .arg("--record")
            .arg(self.desktop.out.join("ports.script"))
            .arg(&self.image);
        let app = desktop.insert(Desktop::start(&mut cmd)?);
        let deadline = Deadline::after(timeout)?.cancellable(stop);
        while !endpoint.try_exists()? {
            if let Some(status) = app.child.exited()? {
                report["checks"]["the desktop wrote its control file"] = json!(false);
                anyhow::bail!("the desktop exited with {status}");
            }
            if let Err(e) = deadline.pause(Duration::from_millis(20)) {
                report["checks"]["the desktop wrote its control file"] = json!(false);
                return Err(e).context("waiting for the desktop control file");
            }
        }
        let session = Session::connect_until(endpoint, deadline)?;
        ensure!(
            session.hello["protocol"] == 1
                && session.hello["field"] == 0
                && session.hello["timeline"] == 0
                && session.hello["session"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty()),
            "unexpected starting session"
        );
        let mut driver = Driver {
            session,
            report,
            stop,
            timeout,
            field: 0,
        };
        let order = driver.inputs(pads, &nodes)?;
        let target = order.iter().position(|&p| p == motor).unwrap();
        driver.rumble(motor, &pads[target])?;
        driver.hotplug(pads, order, motor)?;
        app.child.quit(
            driver.session,
            Deadline::after(timeout)?.cancellable(stop),
            driver.report,
        )?;
        let status = app
            .child
            .wait(Deadline::after(timeout)?.cancellable(stop))?;
        report["checks"]["clean exit"] = json!(status.success());
        Ok(target)
    }
}

#[cfg(test)]
mod tests;
