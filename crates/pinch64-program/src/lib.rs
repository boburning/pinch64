// SPDX-License-Identifier: GPL-3.0-or-later

//! Offline program preparation. Maps describe observed and inferred code, never
//! authority to replace guest behavior. This crate has no engine or compiler
//! dependency. The research runner checks the emitted plan against live words.

mod build;
pub mod carry;
pub mod explore;
mod fallback;
use pinch64_artifacts as input;
mod key;
mod map;
pub mod native;
mod origin;
pub mod process;
mod record;
mod share;

pub use build::{BuildOptions, Sweep, build};
pub use fallback::{FALLBACK_LIMIT, Fallback, rebuild};
pub use input::{digest, parse_json, read_input, write_new};
pub use key::MapKey;
pub use map::{CodeMap, Function, Relocation, Section};
pub use origin::code_origin;
pub use record::RetireRecord;
pub use share::{Verdict, measure};

use anyhow::{Result, ensure};
use serde_json::{Value, json};

/// The downstream bound on a single input document or derived image.
pub const LIMIT: usize = 64 * 1024 * 1024;

pub(crate) fn big_endian(image: &[u8]) -> Result<()> {
    ensure!(
        !matches!(
            image.get(..4),
            Some([0x37, 0x80, 0x40, 0x12] | [0x40, 0x12, 0x37, 0x80])
        ),
        "the image is not in z64 byte order"
    );
    Ok(())
}

/// Digest of a whole file, such as an executable, without keeping it.
pub fn file_digest(path: &std::path::Path) -> Result<String> {
    ensure!(
        path.is_file() && !path.is_symlink(),
        "an expected file is missing or incomplete"
    );
    let source = std::fs::File::open(path)?;
    ensure!(
        source.metadata()?.len() > 0,
        "an expected file is missing or incomplete"
    );
    Ok(input::digest_reader(source)?)
}

/// Append guest-memory dumps to a z64 image in order, without padding.
/// Digests bind each part and the whole. They do not attest its origin.
pub fn derive_image(image: &[u8], dumps: &[impl AsRef<[u8]>]) -> Result<(Vec<u8>, Value)> {
    big_endian(image)?;
    ensure!(
        !image.is_empty() && image.len().is_multiple_of(4),
        "the image is empty or not whole words"
    );
    ensure!(!dumps.is_empty(), "no memory dump");
    let part = |data: &[u8], offset: usize| {
        json!({
            "offset": offset, "bytes": data.len(), "sha256": digest(data)
        })
    };
    let mut whole = image.to_vec();
    let mut parts = Vec::new();
    for dump in dumps {
        let dump = dump.as_ref();
        ensure!(
            !dump.is_empty() && dump.len().is_multiple_of(4),
            "a memory dump is empty or not whole words"
        );
        ensure!(
            dump.len() <= LIMIT.saturating_sub(whole.len()),
            "the derived image is larger than the readers accept"
        );
        parts.push(part(dump, whole.len()));
        whole.extend_from_slice(dump);
    }
    let layout = json!({
        "format":"pinch64-derived-image","version":1,
        "cartridge":part(image, 0),"parts":parts,"bytes":whole.len(),"sha256":digest(&whole)
    });
    Ok((whole, layout))
}
