// SPDX-License-Identifier: GPL-3.0-or-later

//! Bounded archive payloads shared by private inputs and movie inspection.
//! Each caller constrains the member count, type and size for its format.

use anyhow::{Context, Result, ensure};
use flate2::{Decompress, FlushDecompress, Status};

/// zip 9.10.1 may allocate an extensible ZIP64 end record before walking
/// the directory. The supported small archives fit in classic ZIP. Reject
/// a ZIP64 locator preceding any end record in the library's search range.
pub(crate) fn classic_directory(data: &[u8]) -> Result<()> {
    use zip::unstable::format::blocks::Zip32CentralDirectoryEnd;
    const TAIL: usize = (1 << 16) + size_of::<Zip32CentralDirectoryEnd>() + 4 + 20;
    ensure!(
        !data[data.len().saturating_sub(TAIL)..]
            .windows(24)
            .any(|w| w[..4] == *b"PK\x06\x07" && w[20..] == *b"PK\x05\x06"),
        "ZIP64 directories are unsupported"
    );
    Ok(())
}

pub(crate) fn decode(encoded: &[u8], deflated: bool, actual: usize, crc: u32) -> Result<Vec<u8>> {
    let raw = if deflated {
        let mut bytes = vec![0; actual + 1];
        let mut decoder = Decompress::new(false);
        let status = decoder
            .decompress(encoded, &mut bytes, FlushDecompress::Finish)
            .context("invalid deflate stream")?;
        ensure!(
            status == Status::StreamEnd
                && decoder.total_in() == encoded.len() as u64
                && decoder.total_out() == actual as u64,
            "incomplete or overlong deflate stream"
        );
        bytes.truncate(actual);
        bytes
    } else {
        encoded.to_vec()
    };
    ensure!(
        raw.len() == actual && crc32fast::hash(&raw) == crc,
        "ZIP member length or CRC mismatch"
    );
    Ok(raw)
}
