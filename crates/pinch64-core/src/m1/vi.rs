// SPDX-License-Identifier: GPL-3.0-or-later

use super::{CPU_HZ, NTSC_VIDEO_HZ, cpu_ticks};

const CLOCKS_PER_LINE: u128 = 3094;
const LINES_PER_FIELD: u128 = 263;
pub(super) const CLOCKS_PER_FIELD: u128 = CLOCKS_PER_LINE * LINES_PER_FIELD;
const V_TOTAL: u32 = 525;
const H_TOTAL: u32 = 3093;
const RGBA5551_REPLICATE: u32 = 0x302;

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VideoFrame {
    pub width: u16,
    pub height: u16,
    /// Row-major RGBA5551 pixels in ascending address order, each big-endian.
    pub rgba5551_be: Vec<u8>,
}

/// Why the VI produced no frame for a field.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum VideoError {
    /// The VI registers select a mode outside the modeled subset.
    UnsupportedMode,
    /// The framebuffer extends past the end of RDRAM.
    OutsideRam,
}

impl std::fmt::Display for VideoError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::UnsupportedMode => "the VI mode is outside the modeled subset",
            Self::OutsideRam => "the framebuffer extends past the end of RDRAM",
        })
    }
}

impl std::error::Error for VideoError {}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Vi {
    control: u32,
    origin: u32,
    width: u16,
    h_video: u32,
    v_video: u32,
    x_scale: u32,
    y_scale: u32,
    field: u64,
    next: Option<u64>,
    frame: Result<Option<VideoFrame>, VideoError>,
}

impl Default for Vi {
    fn default() -> Self {
        Self {
            control: 0,
            origin: 0,
            width: 0,
            h_video: 0,
            v_video: 0,
            x_scale: 0x400,
            y_scale: 0x400,
            field: 0,
            next: Some(cpu_ticks(CLOCKS_PER_FIELD) as u64),
            frame: Ok(None),
        }
    }
}

impl Vi {
    pub(super) fn next_field(&self) -> Option<u64> {
        self.next
    }

    pub(super) fn frame(&self) -> Result<Option<&VideoFrame>, VideoError> {
        self.frame
            .as_ref()
            .map(Option::as_ref)
            .map_err(|error| *error)
    }

    pub(super) fn read(&self, register: u32, tick: u64) -> Option<u32> {
        match register {
            0 => Some(self.control),
            4 => Some(self.origin),
            8 => Some(u32::from(self.width)),
            0x10 => {
                if self.control & 3 == 0 {
                    return Some(0);
                }
                let clocks = u128::from(tick) * NTSC_VIDEO_HZ / CPU_HZ;
                let line = (clocks % CLOCKS_PER_FIELD) / CLOCKS_PER_LINE;
                Some((line as u32) * 2)
            }
            0x18 => Some(V_TOTAL),
            0x1c => Some(H_TOTAL),
            0x24 => Some(self.h_video),
            0x28 => Some(self.v_video),
            0x30 => Some(self.x_scale),
            0x34 => Some(self.y_scale),
            _ => None,
        }
    }

    pub(super) fn write(&mut self, register: u32, value: u32) -> bool {
        match register {
            0 => self.control = value,
            4 => self.origin = value & 0x00ff_ffff,
            8 => self.width = (value & 0xfff) as u16,
            0x14 if value == 0x03e5_2239 => (), // NTSC burst timing
            0x18 if value == V_TOTAL => (),
            0x1c if value == H_TOTAL => (),
            0x20 if value == 0x0c15_0c15 => (), // equal NTSC leap periods
            0x24 => self.h_video = value & 0x03ff_03ff,
            0x28 => self.v_video = value & 0x03ff_03ff,
            0x2c if value == 0x000e_0204 => (), // NTSC vertical burst window
            0x30 => self.x_scale = value,
            0x34 => self.y_scale = value,
            _ => return false,
        }
        true
    }

    pub(super) fn advance(&mut self, tick: u64, ram: &[u8]) {
        if self.next == Some(tick) {
            self.field += 1;
            self.next = cpu_ticks((u128::from(self.field) + 1) * CLOCKS_PER_FIELD)
                .try_into()
                .ok();
            self.frame = self.scanout(ram);
        }
    }

    fn scanout(&self, ram: &[u8]) -> Result<Option<VideoFrame>, VideoError> {
        if self.control & 3 == 0 || self.h_video == 0 || self.v_video == 0 {
            return Ok(None);
        }
        if self.control != RGBA5551_REPLICATE
            || self.x_scale != 0x400
            || self.y_scale != 0x400
            || !self.origin.is_multiple_of(8)
        {
            return Err(VideoError::UnsupportedMode);
        }
        let width = span(self.h_video).ok_or(VideoError::UnsupportedMode)?;
        let lines = span(self.v_video).ok_or(VideoError::UnsupportedMode)?;
        let height = lines / 2;
        if width == 0 || height == 0 || !lines.is_multiple_of(2) || width > self.width {
            return Err(VideoError::UnsupportedMode);
        }
        let row_bytes = usize::from(width) * 2;
        let stride = usize::from(self.width) * 2;
        let height_usize = usize::from(height);
        let start = self.origin as usize;
        let end = start + (height_usize - 1) * stride + row_bytes;
        let source = ram.get(start..end).ok_or(VideoError::OutsideRam)?;
        let mut rgba5551_be = Vec::with_capacity(row_bytes * height_usize);
        for row in source.chunks(stride) {
            rgba5551_be.extend_from_slice(&row[..row_bytes]);
        }
        Ok(Some(VideoFrame {
            width,
            height,
            rgba5551_be,
        }))
    }
}

fn span(register: u32) -> Option<u16> {
    ((register & 0x3ff) as u16).checked_sub((register >> 16) as u16)
}

impl Vi {
    pub(super) const MAX_ENCODED: usize = 6 * 4 + 2 + 1 + 4 + 1023 * 511 * 2;

    pub(super) fn encode(&self, output: &mut Vec<u8>) {
        for register in [
            self.control,
            self.origin,
            self.h_video,
            self.v_video,
            self.x_scale,
            self.y_scale,
        ] {
            output.extend(register.to_be_bytes());
        }
        output.extend(self.width.to_be_bytes());
        match &self.frame {
            Ok(None) => output.push(0),
            Ok(Some(frame)) => {
                output.push(1);
                output.extend(frame.width.to_be_bytes());
                output.extend(frame.height.to_be_bytes());
                output.extend_from_slice(&frame.rgba5551_be);
            }
            Err(VideoError::UnsupportedMode) => output.push(2),
            Err(VideoError::OutsideRam) => output.push(3),
        }
    }

    pub(super) fn decode(reader: &mut super::codec::Reader<'_>, tick: u64) -> Option<Self> {
        let control = reader.u32()?;
        let origin = reader.u32()?;
        let h_video = reader.u32()?;
        let v_video = reader.u32()?;
        let x_scale = reader.u32()?;
        let y_scale = reader.u32()?;
        let width = reader.u16()?;
        if origin > 0xff_ffff || width > 0xfff || (h_video | v_video) & !0x03ff_03ff != 0 {
            return None;
        }
        let field = (u128::from(tick) * NTSC_VIDEO_HZ / (CPU_HZ * CLOCKS_PER_FIELD)) as u64;
        let next = cpu_ticks((u128::from(field) + 1) * CLOCKS_PER_FIELD)
            .try_into()
            .ok();
        let frame = match reader.byte()? {
            0 => Ok(None),
            1 => {
                let width = reader.u16()?;
                let height = reader.u16()?;
                if !(1..=1023).contains(&width) || !(1..=511).contains(&height) {
                    return None;
                }
                let size = usize::from(width) * usize::from(height) * 2;
                let rgba5551_be = reader.take(size)?.to_vec();
                Ok(Some(VideoFrame {
                    width,
                    height,
                    rgba5551_be,
                }))
            }
            2 => Err(VideoError::UnsupportedMode),
            3 => Err(VideoError::OutsideRam),
            _ => return None,
        };
        Some(Self {
            control,
            origin,
            width,
            h_video,
            v_video,
            x_scale,
            y_scale,
            field,
            next,
            frame,
        })
    }
}
