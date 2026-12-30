// SPDX-License-Identifier: GPL-3.0-or-later

//! Independent boundary check for the headless state envelope. The
//! engine alone validates and interprets the private machine snapshot.

use crate::{LIMIT, digest, read_input};
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};
use std::path::Path;

pub(super) struct State {
    pub sha256: String,
    pub request: u32,
    render: bool,
}

impl State {
    pub fn identity(&self) -> Value {
        json!({"sha256":self.sha256,"request":self.request,"render_scale":self.render.then_some(1)})
    }

    pub fn read(path: &Path, render: bool) -> Result<Self> {
        let error = || {
            anyhow!("start state is missing, damaged or not a supported headless cartridge state")
        };
        let data = read_input(path, LIMIT).map_err(|_| error())?;
        let mut header = data.splitn(3, |&b| b == b'\n');
        ensure!(
            header.next() == Some(b"pinch64-cartridge-state 1".as_slice()),
            error()
        );
        let hash = header.next().ok_or_else(error)?;
        let covered = header.next().ok_or_else(error)?;
        ensure!(
            hash == format!("sha256 {}", digest(covered)).as_bytes(),
            error()
        );
        let mut payload = covered.splitn(3, |&b| b == b'\n');
        let field = payload
            .next()
            .and_then(|line| line.strip_prefix(b"request "))
            .ok_or_else(error)?;
        ensure!(
            field.len() <= 10 && field.iter().all(u8::is_ascii_digit),
            error()
        );
        let request = std::str::from_utf8(field)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or_else(error)?;
        let scale = payload
            .next()
            .and_then(|line| line.strip_prefix(b"render-scale "))
            .ok_or_else(error)?;
        ensure!(
            matches!(scale, b"none" | b"1" | b"2") && payload.next().is_some_and(|p| !p.is_empty()),
            error()
        );
        ensure!(
            if render {
                scale == b"1"
            } else {
                scale == b"none"
            },
            "start state has other render options, use a state with the explorer's render choice and scale"
        );
        Ok(Self {
            sha256: digest(&data),
            request,
            render,
        })
    }

    pub fn snapshot(path: &Path, render: bool, request: u32) -> Result<String> {
        ensure!(
            !path.is_symlink(),
            "a deep-start snapshot is not a regular state file"
        );
        let state = Self::read(path, render)?;
        ensure!(
            state.request == request,
            "a deep-start snapshot is not at the expected request"
        );
        Ok(state.sha256)
    }
}
