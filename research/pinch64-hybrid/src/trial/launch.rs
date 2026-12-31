// SPDX-License-Identifier: GPL-3.0-or-later

//! The console a run starts with, and its controller input.

use super::super::Launch;
use super::{Error, hex};
use pinch64_core::EepromMode;
use pinch64_host::script::{Script, Start};
use pinch64_hybrid_machine::{CartridgeCpu, CartridgeImage, ControllerState, Machine};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// The largest input script and save file read.
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const ENDS: &str = "the input script ends before the run";

pub(super) struct Input {
    script: Option<Script>,
    report: Option<Value>,
}

fn read(path: &Path) -> Result<(Vec<u8>, String), Error> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|error| format!("{}: {error}", path.display()))?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("the input script or save is too large".into());
    }
    let digest = hex(Sha256::digest(&bytes).into());
    Ok((bytes, digest))
}

/// Boot `image` on the console `launch` describes, for at least `fields`
/// requests.
pub(super) fn start(
    image: CartridgeImage,
    launch: &Launch,
    fields: u32,
) -> Result<(Machine, Input), Error> {
    let program = hex(image.sha256());
    let has_clock = image.has_joybus_clock();
    let save = launch.save.as_deref().map(read).transpose()?;
    let (save, save_sha256) = save.unzip();
    let mut machine = match save {
        Some(bytes) => Machine::start_cartridge_ipl3_with_save(image, bytes.into_boxed_slice())?,
        None => Machine::start_cartridge_ipl3(image)?,
    };
    if launch.expansion_pak {
        machine.install_expansion_pak()?;
    }
    let input = launch.input.as_deref().map(read).transpose()?;
    let (text, input_sha256) = input.unzip();
    let report =
        (save_sha256.is_some() || launch.expansion_pak || input_sha256.is_some()).then(|| {
            json!({
                "save_sha256": save_sha256,
                "expansion_pak": launch.expansion_pak,
                "input_sha256": input_sha256,
            })
        });
    let script = match text {
        Some(text) => {
            let script = Script::parse(&String::from_utf8(text)?)?;
            if script.start().is_some() && has_clock {
                // The recorded clock would have to be adopted first.
                return Err("a declared start is unsupported for a cartridge with a clock".into());
            }
            if script.end().is_some_and(|end| end < u64::from(fields)) {
                return Err(ENDS.into());
            }
            script.check(
                &program,
                &Start::Boot {
                    expansion_pak: launch.expansion_pak,
                    console: Default::default(),
                    eeprom_mode: EepromMode::Timed,
                    save: save_sha256,
                    clock: None,
                    pak: None,
                    ports: [None, None, None],
                },
            )?;
            Some(script)
        }
        None => None,
    };
    Ok((machine, Input { script, report }))
}

impl Input {
    /// Hold the script's state for this request, counted from power-on.
    pub(super) fn hold(&self, cpu: &mut CartridgeCpu, request: u64) -> Result<(), Error> {
        let Some(script) = &self.script else {
            return Ok(());
        };
        if script.end().is_some_and(|end| end <= request) {
            return Err(ENDS.into());
        }
        let ports = script.ports_at(request).map(|state| {
            state.map(|state| ControllerState {
                buttons: state.buttons,
                x: state.x,
                y: state.y,
            })
        });
        if !cpu.set_controllers(ports) {
            return Err("the console refused the controller input".into());
        }
        Ok(())
    }

    /// What was added to the cartridge, if anything.
    pub(super) fn report(self) -> Option<Value> {
        self.report
    }
}
