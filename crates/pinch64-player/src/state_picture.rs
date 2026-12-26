// SPDX-License-Identifier: GPL-3.0-or-later

//! A small picture beside each save state, to tell the slots apart:
//! `<state>.png` next to `<state>.state`. The file is a PNG with the digest
//! that its state's file starts with after the end of the image, where other
//! programs ignore it. A picture without that digest is not of that state.
//! Nothing that a state restores depends on it.

use std::fs::{self, File};
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use image::imageops::FilterType;
use image::{ImageFormat, ImageReader, Limits, RgbaImage};
use pinch64_host::write_owned_state;

use crate::states::{DIGEST, STATE_SLOTS};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;
/// Well over an incompressible picture of that size.
const FILE_LIMIT: u64 = 1 << 20;

/// The game as the window showed it when a state was saved, in its 4:3 shape.
#[derive(Debug, Eq, PartialEq)]
pub struct StatePicture(RgbaImage);

impl StatePicture {
    pub fn size(&self) -> (u32, u32) {
        self.0.dimensions()
    }

    /// Opaque rows of RGBA.
    pub fn rgba(&self) -> &[u8] {
        self.0.as_raw()
    }
}

/// A picture of the game in its own resolution, as opaque rows of RGBA.
pub struct Shown {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Shown {
    pub(crate) fn shrink(self) -> Option<StatePicture> {
        let picture = RgbaImage::from_raw(self.width, self.height, self.rgba)
            .filter(|picture| !picture.is_empty())?;
        let small = image::imageops::resize(&picture, WIDTH, HEIGHT, FilterType::Triangle);
        Some(StatePicture(small))
    }
}

/// The picture of each slot's state, set by the state writer beside play.
#[derive(Debug, Default)]
pub(crate) struct Pictures([Mutex<Option<Arc<StatePicture>>>; STATE_SLOTS]);

impl Pictures {
    /// Those kept beside these states.
    pub(crate) fn load(states: &[PathBuf; STATE_SLOTS]) -> Self {
        Self(states.each_ref().map(|state| {
            let picture = load(state).unwrap_or_else(|error| {
                report_error!("read a state's picture: {error}");
                None
            });
            Mutex::new(picture.map(Arc::new))
        }))
    }

    pub(crate) fn get(&self, slot: usize) -> Option<Arc<StatePicture>> {
        self.0[slot]
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn set(&self, slot: usize, picture: Option<Arc<StatePicture>>) {
        *self.0[slot].lock().unwrap_or_else(PoisonError::into_inner) = picture;
    }
}

fn path(state: &Path) -> PathBuf {
    state.with_extension("png")
}

/// Keep the picture of the state just written with this digest, or forget
/// the picture of the state it replaced.
pub(crate) fn store(
    state: &Path,
    digest: &[u8; DIGEST],
    picture: Option<&StatePicture>,
) -> io::Result<()> {
    let path = path(state);
    let Some(picture) = picture else {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    };
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::from(picture.0.clone())
        .into_rgb8()
        .write_to(&mut bytes, ImageFormat::Png)
        .map_err(io::Error::other)?;
    let mut bytes = bytes.into_inner();
    bytes.extend(digest);
    write_owned_state(&path, &bytes).map_err(io::Error::other)
}

/// None without a picture, or if it is not of this state.
fn load(state: &Path) -> io::Result<Option<StatePicture>> {
    let path = path(state);
    // Opening a pipe or a device could wait forever.
    match fs::metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
        Ok(found) if !found.is_file() || found.len() > FILE_LIMIT => {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(_) => {}
    }
    let Some(digest) = crate::states::digest(state)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    File::open(&path)?
        .take(FILE_LIMIT)
        .read_to_end(&mut bytes)?;
    let Some(png) = bytes.strip_suffix(&digest) else {
        return Ok(None);
    };
    let mut reader = ImageReader::with_format(Cursor::new(png), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(WIDTH);
    limits.max_image_height = Some(HEIGHT);
    limits.max_alloc = Some(4 << 20);
    reader.limits(limits);
    let picture = reader.decode().map_err(io::Error::other)?.into_rgba8();
    if picture.dimensions() != (WIDTH, HEIGHT) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(StatePicture(picture)))
}
