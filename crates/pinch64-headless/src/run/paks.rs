// SPDX-License-Identifier: GPL-3.0-or-later

//! Cold-boot accessories and explicit final card exports. Each port gets an independent copy. There
//! is no live swap or writeback during a headless replay.

use pinch64_host::script::Pak;
use pinch64_host::{Accessory, CONTROLLER_PAK_BYTES, CartridgeSession, sha256_hex};
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub struct PakOptions {
    /// Mount a copy of an existing 32 KiB Controller Pak on port 1. Guest
    /// writes affect the copy only.
    #[arg(long, value_name = "FILE")]
    controller_pak: Option<PathBuf>,
    /// Mount a Rumble Pak on port 1 and report its final guest motor state
    /// and which requests ended with the motor on.
    #[arg(long, conflicts_with = "controller_pak")]
    rumble_pak: bool,
    /// Mount an independent copy of an existing 32 KiB Controller Pak on
    /// port 2, 3 or 4. Repeatable.
    #[arg(long, value_name = "PORT=FILE", value_parser = extra_port_file)]
    port_controller_pak: Vec<(usize, PathBuf)>,
    /// Mount a Rumble Pak on port 2, 3 or 4. Repeatable.
    #[arg(long, value_name = "PORT", value_parser = clap::value_parser!(u8).range(2..=4))]
    port_rumble_pak: Vec<u8>,
    /// Export the final raw Controller Pak on port 1–4 to a new file.
    /// Repeat once per mounted card. Existing files are never replaced.
    #[arg(long, value_name = "PORT=FILE", value_parser = port_file)]
    pak_out: Vec<(usize, PathBuf)>,
}

fn port_file(text: &str) -> Result<(usize, PathBuf), String> {
    let (port, file) = text
        .split_once('=')
        .filter(|(_, file)| !file.is_empty())
        .ok_or("expected PORT=FILE with a nonempty file name")?;
    let index = match port {
        "1" => 0,
        "2" => 1,
        "3" => 2,
        "4" => 3,
        _ => return Err("expected a controller port from 1 to 4".into()),
    };
    Ok((index, file.into()))
}

fn extra_port_file(text: &str) -> Result<(usize, PathBuf), String> {
    match port_file(text)? {
        (0, _) => Err("use --controller-pak FILE for port 1".into()),
        other => Ok(other),
    }
}

impl PakOptions {
    pub fn outputs(&self) -> impl Iterator<Item = (&'static str, &Path)> {
        self.pak_out
            .iter()
            .map(|(_, path)| ("--pak-out", path.as_path()))
    }

    // Include every card we can load in the output alias check.
    fn cards(&self) -> impl Iterator<Item = (usize, &Path)> {
        self.controller_pak
            .iter()
            .map(|path| (0, path.as_path()))
            .chain(
                self.port_controller_pak
                    .iter()
                    .map(|(index, path)| (*index, path.as_path())),
            )
    }

    pub fn files(&self) -> impl Iterator<Item = (&'static str, &Path)> {
        self.cards().map(|(index, path)| {
            let name = if index == 0 {
                "--controller-pak"
            } else {
                "--port-controller-pak"
            };
            (name, path)
        })
    }

    pub fn read(&self) -> Result<[Option<Accessory>; 4], String> {
        let mut paks = [None, None, None, None];
        if self.rumble_pak {
            paks[0] = Some(Accessory::RumblePak);
        }
        for &port in &self.port_rumble_pak {
            let slot = &mut paks[usize::from(port - 1)];
            if slot.replace(Accessory::RumblePak).is_some() {
                return Err(format!("more than one Pak for port {port}"));
            }
        }
        for (port, path) in self.cards() {
            if paks[port].is_some() {
                return Err(format!("more than one Pak for port {}", port + 1));
            }
            let data =
                crate::case::read_bounded(path, CONTROLLER_PAK_BYTES as u64, "Controller Pak")
                    .map_err(|e| e.to_string())?;
            let card = data
                .into_boxed_slice()
                .try_into()
                .map_err(|_| format!("{}: expected a 32 KiB Controller Pak", path.display()))?;
            paks[port] = Some(Accessory::ControllerPak(card));
        }
        let mut requested = [false; 4];
        for &(port, _) in &self.pak_out {
            if std::mem::replace(&mut requested[port], true) {
                return Err(format!("more than one --pak-out for port {}", port + 1));
            }
            if !matches!(paks[port], Some(Accessory::ControllerPak(_))) {
                return Err(format!(
                    "--pak-out requires a Controller Pak on port {}",
                    port + 1
                ));
            }
        }
        Ok(paks)
    }

    pub fn export(
        &self,
        session: &CartridgeSession,
        problems: &mut Vec<String>,
    ) -> [Option<bool>; 4] {
        let mut written = [None; 4];
        for (port, path) in &self.pak_out {
            // Mounts cannot change during replay, even on a scripted disconnect.
            let bytes = card(session, *port).expect("validated Controller Pak");
            let result = pinch64_host::create_owned_state(path, bytes);
            written[*port] = Some(result.is_ok());
            if let Err(error) = result {
                problems.push(format!(
                    "--pak-out {}={}: {error}",
                    port + 1,
                    path.display()
                ));
            }
        }
        written
    }
}

fn card(session: &CartridgeSession, port: usize) -> Option<&[u8; CONTROLLER_PAK_BYTES]> {
    if port == 0 {
        session.controller_pak()
    } else {
        session.extra_controller_pak(port)
    }
}

fn motor(session: &CartridgeSession, port: usize) -> Option<bool> {
    if port == 0 {
        session.rumble()
    } else {
        session.extra_rumble(port)
    }
}

pub fn identities(session: &CartridgeSession) -> [Option<Pak>; 4] {
    std::array::from_fn(|port| {
        card(session, port)
            .map(|bytes| Pak::Controller(sha256_hex(bytes)))
            .or_else(|| motor(session, port).map(|_| Pak::Rumble))
    })
}

/// Requests, counted from 1, that ended with a port's guest motor on. A
/// pulse that starts and stops within one request is not seen.
#[derive(Clone, Copy, Default, serde::Serialize)]
pub struct MotorRequests {
    pub on_requests: u32,
    pub first_on: Option<u32>,
    pub last_on: Option<u32>,
}

#[derive(Default)]
pub struct MotorLog([MotorRequests; 4]);

impl MotorLog {
    /// Note the motor state of every Rumble Pak after `request`.
    pub fn sample(&mut self, session: &CartridgeSession, request: u32) {
        for (port, log) in self.0.iter_mut().enumerate() {
            if motor(session, port) == Some(true) {
                log.on_requests += 1;
                log.first_on.get_or_insert(request);
                log.last_on = Some(request);
            }
        }
    }
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Report {
    Controller {
        initial_sha256: String,
        final_sha256: String,
        changed: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        written: Option<bool>,
    },
    Rumble {
        motor_on: bool,
        #[serde(flatten)]
        requests: MotorRequests,
    },
}

pub fn reports(
    session: &CartridgeSession,
    mut initial: [Option<Pak>; 4],
    written: [Option<bool>; 4],
    motors: &MotorLog,
) -> [Option<Report>; 4] {
    std::array::from_fn(|port| {
        Some(match initial[port].take()? {
            Pak::Controller(initial_sha256) => {
                let final_sha256 = sha256_hex(card(session, port).expect("mounted card"));
                Report::Controller {
                    written: written[port],
                    changed: initial_sha256 != final_sha256,
                    initial_sha256,
                    final_sha256,
                }
            }
            Pak::Rumble => Report::Rumble {
                motor_on: motor(session, port).expect("mounted Rumble Pak"),
                requests: motors.0[port],
            },
            Pak::Transfer { .. } => {
                unreachable!("headless runs mount only Controller or Rumble Paks")
            }
        })
    })
}
