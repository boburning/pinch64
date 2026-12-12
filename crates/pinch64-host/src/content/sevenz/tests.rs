// SPDX-License-Identifier: GPL-3.0-or-later

use super::super::tests::{Scratch, game, ready};
use super::*;

type Folder<'a> = &'a [(&'a str, &'a [u8])];

// Author normal tiny 7z files from the existing redistributable test cartridge.
// Each folder uses one legal uncompressed LZMA2 packet. No writer feature or
// external tool is needed at test time. See ip7z/7zip DOC/7zFormat.txt.
fn fixture(folders: &[Folder<'_>], encoded: bool, payload_crc: bool) -> Vec<u8> {
    let mut packed = Vec::new();
    let mut header = vec![0x01, 0x04]; // Header, MainStreamsInfo.
    streams(&mut header, &mut packed, folders, payload_crc);

    header.push(0x05); // FilesInfo.
    let names = folders.iter().flat_map(|folder| folder.iter());
    size(&mut header, names.clone().count());
    let mut names_property = vec![0]; // Inline names.
    for (name, _) in names {
        for word in name.encode_utf16().chain([0]) {
            names_property.extend(word.to_le_bytes());
        }
    }
    header.push(0x11); // Name.
    size(&mut header, names_property.len());
    header.extend(names_property);
    header.extend([0, 0]); // End FilesInfo and Header.

    if encoded {
        let mut outer = vec![0x17]; // EncodedHeader.
        streams(&mut outer, &mut packed, &[&[("", &header)]], true);
        header = outer;
    }

    let mut start = Vec::new();
    start.extend((packed.len() as u64).to_le_bytes());
    start.extend((header.len() as u64).to_le_bytes());
    start.extend(crc32fast::hash(&header).to_le_bytes());
    let mut bytes = b"7z\xbc\xaf\x27\x1c\0\x04".to_vec();
    bytes.extend(crc32fast::hash(&start).to_le_bytes());
    bytes.extend(start);
    bytes.extend(packed);
    bytes.extend(header);
    bytes
}

fn streams(header: &mut Vec<u8>, packed: &mut Vec<u8>, folders: &[Folder<'_>], crc: bool) {
    header.push(0x06); // PackInfo.
    size(header, packed.len());
    size(header, folders.len());
    header.push(0x09); // Size.
    let mut decoded = Vec::new();
    for folder in folders {
        let bytes: Vec<u8> = folder
            .iter()
            .flat_map(|(_, bytes)| bytes.iter().copied())
            .collect();
        size(header, bytes.len() + 4);
        packed.push(0x01); // Uncompressed packet, reset dictionary.
        packed.extend(u16::try_from(bytes.len() - 1).unwrap().to_be_bytes());
        packed.extend_from_slice(&bytes);
        packed.push(0); // End LZMA2 stream.
        decoded.push(bytes);
    }
    header.extend([0, 0x07, 0x0b]); // End PackInfo, UnpackInfo, Folder.
    size(header, folders.len());
    header.push(0); // Inline folders.
    for _ in folders {
        header.extend([1, 0x21, 0x21, 1, 0]); // One LZMA2 coder, 4 KiB dictionary.
    }
    header.push(0x0c); // CodersUnpackSize.
    for bytes in &decoded {
        size(header, bytes.len());
    }
    if crc {
        header.extend([0x0a, 1]); // CRC, all defined.
        for bytes in decoded {
            header.extend(crc32fast::hash(&bytes).to_le_bytes());
        }
    }
    header.push(0); // End UnpackInfo.
    if folders.iter().any(|folder| folder.len() > 1) {
        header.extend([0x08, 0x0d]); // SubStreamsInfo, NumUnpackStream.
        for folder in folders {
            size(header, folder.len());
        }
        header.push(0x09); // Size.
        for folder in folders {
            for (_, bytes) in &folder[..folder.len() - 1] {
                size(header, bytes.len());
            }
        }
        header.push(0); // End SubStreamsInfo.
    }
    header.push(0); // End StreamsInfo.
}

fn size(bytes: &mut Vec<u8>, value: usize) {
    if value < 0x80 {
        bytes.push(value as u8);
    } else {
        assert!(value < 0x4000);
        bytes.extend([0x80 | (value >> 8) as u8, value as u8]);
    }
}

#[test]
fn non_solid_open_normalizes_all_cartridge_orders_without_writes() {
    let scratch = Scratch::new();
    let original = game();
    for order in [1, 2, 4] {
        let mut bytes = original.clone();
        for word in bytes.chunks_exact_mut(order) {
            word.reverse();
        }
        let packed = fixture(
            &[
                &[("notes", b"an ordinary non-cartridge member")],
                &[("../subdir/cart", &bytes)],
            ],
            false,
            true,
        );
        let path = scratch.file("game.bin", &packed);
        let image = ready(&path);
        assert_eq!(image.bytes(), original);
        assert_eq!(image.sha256(), <[u8; 32]>::from(Sha256::digest(&original)));
        assert_eq!(image.save_capacity(), Some(32 * 1024));
        assert_eq!(fs::read(&path).unwrap(), packed);
        assert!(!path.parent().unwrap().join("subdir").exists());
    }
}

#[test]
fn solid_encoded_open_revalidates_duplicate_names_and_exact_member_bytes() {
    let scratch = Scratch::new();
    let original = game();
    let mut revision = original.clone();
    revision[0x3f] |= 1;
    let pack = |last: &[u8]| {
        fixture(
            &[&[
                ("notes", b"solid prefix"),
                ("cart", &original),
                ("cart", last),
            ]],
            true,
            true,
        )
    };
    let authored = pack(&revision);
    let path = scratch.file("collection.7z", &authored);
    let cancel = AtomicBool::new(false);
    let choose = || match super::super::open(&path, &cancel).unwrap() {
        Content::Choose(choices) => choices,
        Content::Ready(_) => panic!("two cartridges share a name"),
    };
    let choices = choose();
    assert_eq!(choices.labels().collect::<Vec<_>>(), ["cart", "cart"]);
    assert_eq!(choices.select(0, &cancel).unwrap().bytes(), original);
    assert_eq!(choose().select(1, &cancel).unwrap().bytes(), revision);
    assert!(matches!(
        choose().select(2, &cancel),
        Err(Error::UnknownSelection)
    ));

    let choices = choose();
    fs::rename(&path, path.with_extension("renamed")).unwrap();
    fs::write(&path, pack(&original)).unwrap();
    assert_eq!(choices.select(1, &cancel).unwrap().bytes(), revision);

    fs::write(&path, &authored).unwrap();
    let choices = choose();
    for word in revision.as_chunks_mut::<2>().0 {
        word.reverse();
    }
    let replacement = pack(&revision);
    assert_eq!(replacement.len(), authored.len());
    fs::write(&path, &replacement).unwrap();
    assert!(matches!(choices.select(1, &cancel), Err(Error::Changed)));
    assert_eq!(fs::read(&path).unwrap(), replacement);
}

#[test]
fn refuses_unchecked_normal_data_folders_and_preserves_typed_stops() {
    let scratch = Scratch::new();
    let original = game();
    let folders: &[Folder<'_>] = &[&[("notes", b"solid prefix"), ("cart", &original)]];
    let cancel = AtomicBool::new(false);
    let path = scratch.file("unchecked.7z", &fixture(folders, false, false));
    assert!(matches!(
        super::super::open(&path, &cancel),
        Err(Error::Unsupported(
            "7-Zip data blocks require complete CRC coverage"
        ))
    ));

    let packed = fixture(folders, true, true);
    let path = scratch.file("bounded.7z", &packed);
    let mut file = File::open(path).unwrap();
    let len = packed.len() as u64;
    let control = Control::new(&cancel);
    assert!(matches!(
        reader(&mut file, len, control, SIGNATURE_HEADER as u64 + 1),
        Err(Error::Limit("archive exceeded the input read limit"))
    ));
    let mut archive = reader(&mut file, len, control, SELECT_INPUT_LIMIT).unwrap();
    let plans = plan(archive.archive(), control).unwrap();
    let prefix = &plans[0];
    assert!(matches!(
        walk_block(
            &mut archive,
            0,
            prefix,
            &mut (prefix.unpacked - 1),
            control,
            |_, _, _, _| { panic!("the solid block must be refused before decode") }
        ),
        Err(Error::Limit(
            "7-Zip archive exceeded the decoded work limit"
        ))
    ));
    let mut left = prefix.unpacked;
    assert!(matches!(
        walk_block(
            &mut archive,
            0,
            prefix,
            &mut left,
            control,
            |ordinal, _, stream, left| {
                assert_eq!(ordinal, 0);
                read_decoded(stream, &mut [0], left, control)?;
                cancel.store(true, Ordering::Relaxed);
                read_decoded(stream, &mut [0], left, control)
            }
        ),
        Err(Error::Cancelled)
    ));
    assert_eq!(left, prefix.unpacked - 1);
}
