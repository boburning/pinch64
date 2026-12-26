// SPDX-License-Identifier: GPL-3.0-or-later

//! Persistent snapshot bytes and the serde adapters behind them.
//!
//! Layout, all integers little-endian:
//!
//! | Bytes | Content |
//! |---|---|
//! | 20 | tag `pinch64/snapshot/v3\0` |
//! | 32 | schema: SHA-256 of this crate's sources (`build.rs`) |
//! | 32 | layout: SHA-256 of the definitions that the payload's types use (`build/layout.rs`) |
//! | 1 + 32 | cartridge image SHA-256, after a presence byte (0 or 1) |
//! | 1 + 32 | PIF ROM SHA-256, after a presence byte |
//! | 8 | payload length |
//! | n | payload: the snapshot's fields in postcard encoding |
//! | 4 | CRC-32 (IEEE) of every byte before it |
//!
//! The schema names one build of the core's sources and features. A state
//! from another build is refused, unless the caller asked for any build with
//! the same layout: the payload follows the Rust types, so other types would
//! read other fields.
//!
//! The layout can't see what a value means. When a stored value changes its
//! meaning or its valid range but not its type, or when Postcard's format or
//! the way [`encode`] uses it changes, change the version in [`TAG`], which
//! refuses all earlier states.
//!
//! The CRC-32 trailer catches truncation and accidental corruption at
//! a cost small enough for per-frame rewind; it does not stop crafted bytes:
//! `Snapshot::from_bytes` checks shapes against the restoring machine and
//! otherwise trusts the payload to come from an encoder of the same layout.

use crate::m1::SnapshotError;

const TAG: &[u8; 20] = b"pinch64/snapshot/v3\0";
const SCHEMA: [u8; 32] = include!(concat!(env!("OUT_DIR"), "/snapshot_schema.rs"));
const LAYOUT: [u8; 32] = include!(concat!(env!("OUT_DIR"), "/snapshot_layout.rs"));
const DIGEST_BYTES: usize = 32;
const TRAILER_BYTES: usize = 4;
/// The tag, schema and layout, which [`build`] reads.
pub(crate) const BUILD_BYTES: usize = TAG.len() + 2 * DIGEST_BYTES;
const HEADER_BYTES: usize = BUILD_BYTES + 2 * (1 + DIGEST_BYTES) + 8;

/// The schema digest this build writes into snapshots: SHA-256 of the
/// core's sources and enabled features. Equal digests mean the same core
/// build.
pub fn schema() -> [u8; 32] {
    SCHEMA
}

/// Which core build wrote a snapshot's bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SnapshotBuild {
    /// This one.
    This,
    /// Another one, which lays its snapshots out in the same way.
    Other,
}

/// The content a snapshot names but does not carry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Identity {
    pub(crate) cartridge: Option<[u8; 32]>,
    pub(crate) pif_rom: Option<[u8; 32]>,
}

fn put_digest(bytes: &mut Vec<u8>, digest: Option<[u8; 32]>) {
    bytes.push(u8::from(digest.is_some()));
    bytes.extend_from_slice(&digest.unwrap_or_default());
}

fn take_digest(field: &[u8]) -> Result<Option<[u8; 32]>, SnapshotError> {
    let (present, digest) = field.split_first().ok_or(SnapshotError::InvalidState)?;
    let digest: [u8; 32] = digest.try_into().map_err(|_| SnapshotError::InvalidState)?;
    match present {
        0 if digest == [0; 32] => Ok(None),
        1 => Ok(Some(digest)),
        _ => Err(SnapshotError::InvalidState),
    }
}

/// Encode `state`; `payload_hint` is the expected payload size, which saves
/// reallocating a large buffer while it grows.
pub(crate) fn encode<T: serde::Serialize>(
    identity: &Identity,
    state: &T,
    payload_hint: usize,
) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER_BYTES + payload_hint + TRAILER_BYTES);
    bytes.extend_from_slice(TAG);
    bytes.extend_from_slice(&SCHEMA);
    bytes.extend_from_slice(&LAYOUT);
    put_digest(&mut bytes, identity.cartridge);
    put_digest(&mut bytes, identity.pif_rom);
    bytes.extend_from_slice(&[0; 8]);
    // Serialize in place after the header, then fill in the length.
    let mut bytes = postcard::to_extend(state, bytes).expect("snapshot state serializes");
    let length = (bytes.len() - HEADER_BYTES) as u64;
    bytes[HEADER_BYTES - 8..HEADER_BYTES].copy_from_slice(&length.to_le_bytes());
    let trailer = crc32fast::hash(&bytes);
    bytes.extend_from_slice(&trailer.to_le_bytes());
    bytes
}

/// The build that wrote `bytes`, if this one can read them.
pub(crate) fn build(bytes: &[u8]) -> Result<SnapshotBuild, SnapshotError> {
    let rest = bytes.strip_prefix(TAG).ok_or(SnapshotError::Incompatible)?;
    let (schema, rest) = rest
        .split_first_chunk::<DIGEST_BYTES>()
        .ok_or(SnapshotError::Incompatible)?;
    if !rest.starts_with(&LAYOUT) {
        return Err(SnapshotError::Incompatible);
    }
    Ok(if *schema == SCHEMA {
        SnapshotBuild::This
    } else {
        SnapshotBuild::Other
    })
}

pub(crate) fn decode<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
) -> Result<(SnapshotBuild, Identity, T), SnapshotError> {
    let build = build(bytes)?;
    if bytes.len() < HEADER_BYTES + TRAILER_BYTES {
        return Err(SnapshotError::InvalidState);
    }
    let (body, trailer) = bytes.split_at(bytes.len() - TRAILER_BYTES);
    if crc32fast::hash(body).to_le_bytes() != trailer {
        return Err(SnapshotError::InvalidState);
    }
    let rest = &bytes[TAG.len() + 2 * DIGEST_BYTES..];
    let (cartridge, rest) = rest.split_at(1 + DIGEST_BYTES);
    let (pif_rom, rest) = rest.split_at(1 + DIGEST_BYTES);
    let identity = Identity {
        cartridge: take_digest(cartridge)?,
        pif_rom: take_digest(pif_rom)?,
    };
    let (length, rest) = rest.split_at(8);
    let length = u64::from_le_bytes(length.try_into().expect("eight bytes"));
    let payload = &rest[..rest.len() - TRAILER_BYTES];
    if u64::try_from(payload.len()) != Ok(length) {
        return Err(SnapshotError::InvalidState);
    }
    match postcard::take_from_bytes(payload) {
        Ok((state, [])) => Ok((build, identity, state)),
        _ => Err(SnapshotError::InvalidState),
    }
}

/// Byte buffers (`[u8; N]`, `Box<[u8; N]>`, `Box<[u8]>`, `Arc<[u8]>`) as one
/// byte string rather than a sequence of elements.
pub(crate) mod bytes {
    use serde::{Deserializer, Serializer, de::Error};
    use std::sync::Arc;

    /// A field's contiguous bytes.
    pub(crate) trait Bytes {
        fn bytes(&self) -> &[u8];
    }

    impl<const N: usize> Bytes for [u8; N] {
        fn bytes(&self) -> &[u8] {
            self
        }
    }

    impl<const N: usize> Bytes for Box<[u8; N]> {
        fn bytes(&self) -> &[u8] {
            self.as_slice()
        }
    }

    impl Bytes for &[u8] {
        fn bytes(&self) -> &[u8] {
            self
        }
    }

    impl Bytes for Box<[u8]> {
        fn bytes(&self) -> &[u8] {
            self
        }
    }

    impl Bytes for Arc<[u8]> {
        fn bytes(&self) -> &[u8] {
            self
        }
    }

    pub(crate) fn serialize<T: Bytes, S: Serializer>(
        value: &T,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(value.bytes())
    }

    /// Accepts a byte string in one piece; Postcard hands it over borrowed.
    struct Visitor;

    impl<'de> serde::de::Visitor<'de> for Visitor {
        type Value = Vec<u8>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a byte string")
        }

        fn visit_bytes<E: Error>(self, bytes: &[u8]) -> Result<Vec<u8>, E> {
            Ok(bytes.to_vec())
        }

        fn visit_byte_buf<E: Error>(self, bytes: Vec<u8>) -> Result<Vec<u8>, E> {
            Ok(bytes)
        }
    }

    pub(crate) fn deserialize<'de, T: TryFrom<Vec<u8>>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<T, D::Error> {
        let bytes = deserializer.deserialize_byte_buf(Visitor)?;
        let length = bytes.len();
        T::try_from(bytes).map_err(|_| D::Error::invalid_length(length, &"the field's byte count"))
    }
}

/// Arrays longer than serde's 32-element limit, and boxed ones.
pub(crate) mod array {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    pub(crate) fn serialize<T: Serialize, A: AsRef<[T]> + ?Sized, S: Serializer>(
        value: &A,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(value.as_ref())
    }

    pub(crate) fn deserialize<
        'de,
        T: Deserialize<'de>,
        A: TryFrom<Vec<T>>,
        D: Deserializer<'de>,
    >(
        deserializer: D,
    ) -> Result<A, D::Error> {
        let items: Vec<T> = Deserialize::deserialize(deserializer)?;
        let length = items.len();
        A::try_from(items).map_err(|_| D::Error::invalid_length(length, &"the array's length"))
    }
}

/// An optional byte buffer, as [`bytes`] does for a present one.
pub(crate) mod option_bytes {
    use super::bytes::Bytes;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    struct Borrowed<'a, T>(&'a T);

    impl<T: Bytes> Serialize for Borrowed<'_, T> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_bytes(self.0.bytes())
        }
    }

    #[derive(Deserialize)]
    #[serde(bound = "T: TryFrom<Vec<u8>>")]
    struct Owned<T>(#[serde(deserialize_with = "super::bytes::deserialize")] T);

    pub(crate) fn serialize<T: Bytes, S: Serializer>(
        value: &Option<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.as_ref().map(Borrowed).serialize(serializer)
    }

    pub(crate) fn deserialize<'de, T: TryFrom<Vec<u8>>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<T>, D::Error> {
        Ok(Option::<Owned<T>>::deserialize(deserializer)?.map(|owned| owned.0))
    }
}
