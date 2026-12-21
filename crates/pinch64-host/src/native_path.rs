// SPDX-License-Identifier: GPL-3.0-or-later

//! Paths in profile files keep the units of the system that wrote them, so
//! names that are not Unicode survive.

use std::path::{Path, PathBuf};

/// Written beside paths. A path from another system names nothing here.
#[cfg(unix)]
pub const PLATFORM: u8 = 0;
#[cfg(windows)]
pub const PLATFORM: u8 = 1;

/// Longer paths are not stored.
pub const LONGEST: usize = 4096;

/// The length in units, then the units in little-endian order. None for an
/// empty or overlong path.
pub fn encode(path: &Path) -> Option<Vec<u8>> {
    #[cfg(unix)]
    let units: Vec<u8> = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()).to_vec();
    #[cfg(windows)]
    let units: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str()).collect();
    if units.is_empty() || units.len() > LONGEST {
        return None;
    }
    let mut bytes = (units.len() as u16).to_le_bytes().to_vec();
    #[cfg(unix)]
    bytes.extend(units);
    #[cfg(windows)]
    bytes.extend(units.into_iter().flat_map(u16::to_le_bytes));
    Some(bytes)
}

/// Take one encoded path's units off the front. None if it is damaged.
pub fn split(bytes: &[u8], platform: u8) -> Option<(&[u8], &[u8])> {
    let (length, rest) = bytes.split_first_chunk::<2>()?;
    let length = usize::from(u16::from_le_bytes(*length));
    let unit = match platform {
        0 => 1,
        1 => 2,
        _ => return None,
    };
    if length == 0 || length > LONGEST {
        return None;
    }
    rest.split_at_checked(length * unit)
}

/// Units that this system wrote.
pub fn decode(units: &[u8]) -> PathBuf {
    #[cfg(unix)]
    return PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(units));
    #[cfg(windows)]
    {
        let wide = units
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        <std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&wide).into()
    }
}
