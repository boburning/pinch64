// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use pinch64_artifacts::digest;
use pinch64_catalog::{Manifest, Row};
use std::io::{Cursor, Write};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const SPIN: Word = [0xc0, 0, 80, 0];
const EXTREME: Word = [0x20, 0x1a, 128, 127];

fn raw() -> Vec<u8> {
    let mut header = vec![0; 1024];
    header[..8].copy_from_slice(b"M64\x1a\x03\0\0\0");
    header[12] = 93;
    header[20] = 60;
    header[21] = 1;
    header[24] = 4;
    header[28] = 2;
    header[32] = 1;
    header[196..200].copy_from_slice(b"TEST");
    header[228..234].copy_from_slice(b"abcdE\0");
    let plugin = b"TAS Input Plugin 0.6";
    header[418..418 + plugin.len()].copy_from_slice(plugin);
    header.extend([[0; 4], [0; 4], SPIN, EXTREME].as_flattened());
    header
}

fn archive(data: &[u8], method: CompressionMethod) -> Vec<u8> {
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    archive
        .start_file(
            "test.m64",
            SimpleFileOptions::default().compression_method(method),
        )
        .unwrap();
    archive.write_all(data).unwrap();
    archive.finish().unwrap().into_inner()
}

#[test]
fn the_pin_includes_the_tail_but_interpretation_stops_at_the_declared_count_and_prefix_limit() {
    let mut source = raw();
    source.extend([0xff; 160]);
    let pin = digest(&source);
    for data in [
        source.clone(),
        archive(&source, CompressionMethod::Deflated),
        archive(&source, CompressionMethod::Stored),
    ] {
        let movie = movie::parse(data, Some(&pin)).unwrap();
        assert_eq!(movie.bytes, source);
        assert_eq!(movie.samples, [[0; 4], [0; 4], SPIN, EXTREME]);
        assert_eq!(movie.information["trailing_bytes"], 160);
        assert_eq!(movie.information["vis"], 93);
        assert_eq!(
            movie.information["prefix_sha256"],
            digest(&source[1024..1040])
        );
    }
    *source.last_mut().unwrap() = 0;
    assert!(movie::parse(source, Some(&pin)).is_err());
    let mut data = raw();
    data[24..28].copy_from_slice(&2049u32.to_le_bytes());
    data.resize(1024 + 4 * 2048, 0);
    data.extend([0xff; 4]);
    assert_eq!(movie::parse(data, None).unwrap().samples.len(), 2048);
}

#[test]
fn zip_headers_must_agree_and_must_describe_the_entire_deflate_stream() {
    let source = archive(&raw(), CompressionMethod::Deflated);
    let central = source
        .windows(4)
        .position(|sig| sig == b"PK\x01\x02")
        .unwrap();
    for (local, other, bytes) in [
        (22, 24, &1024u32.to_le_bytes()[..]),
        (14, 16, b"abcd"),
        (6, 8, &[1, 0]),
        (8, 10, &[12, 0]),
        (30, 46, b"../a.m64"),
        (30, 46, b"a\\bc.m64"),
        (30, 46, b"tes\0.m64"),
        (30, 46, b"te\ns.m64"),
    ] {
        let mut bad = source.clone();
        for start in [local, central + other] {
            bad[start..start + bytes.len()].copy_from_slice(bytes);
        }
        assert!(movie::parse(bad, None).is_err(), "{bytes:?}");
    }
    for offset in [
        6,
        8,
        14,
        18,
        22,
        26,
        28,
        30,
        central + 42,
        source.len() - 12,
    ] {
        let mut bad = source.clone();
        bad[offset] ^= 1;
        assert!(movie::parse(bad, None).is_err(), "{offset}");
    }
    let mut symlink = source.clone();
    symlink[central + 41] = 0xa0;
    assert!(movie::parse(symlink, None).is_err());
    for size in [0, 97, 98, source.len() - 1] {
        assert!(movie::parse(source[..size].to_vec(), None).is_err());
    }
}

#[test]
fn unsupported_extensions_flags_paks_and_partial_words_fail_closed() {
    for (offset, byte) in [
        (0, 0),
        (4, 2),
        (20, 50),
        (21, 2),
        (22, 1),
        (23, 1),
        (24, 0),
        (24, 5),
        (28, 1),
        (29, 1),
        (30, 1),
        (32, 3),
        (33, 1),
        (34, 1),
        (35, 1),
        (36, 1),
        (234, 1),
        (418, 1),
        (1025, 64),
        (1025, 128),
    ] {
        let mut bad = raw();
        bad[offset] = byte;
        assert!(movie::parse(bad, None).is_err(), "{offset}");
    }
    let mut bad = raw();
    bad.push(0);
    assert!(movie::parse(bad, None).is_err());
}

#[test]
fn inclusive_controls_preserve_other_bits_and_leave_axes_signed() {
    let words = [SPIN; 270];
    let control = cleared(&words, ("B", 260, 266)).unwrap();
    assert_eq!(&control[..260], &words[..260]);
    assert_eq!(control[260..267], [[0x80, 0, 80, 0]; 7]);
    assert_eq!(&control[267..], &words[267..]);
    assert_eq!(
        cleared(&[EXTREME], ("R", 0, 0)).unwrap(),
        [[0x20, 10, 128, 127]]
    );
    assert_eq!(
        cleared(&[EXTREME], ("X", 0, 0)).unwrap(),
        [[0x20, 26, 0, 127]]
    );
    for change in [("A", 1, 0), ("A", 1, 3), ("R", 0, 0), ("Z", 0, 0)] {
        assert!(cleared(&[SPIN], change).is_err());
    }
    let game = "a".repeat(64);
    assert_eq!(
        crate::poll::script(
            &[[16, 0, 0, 129], [0, 0, 127, 128], EXTREME],
            &game,
            true,
            true
        ),
        format!(
            "poll-input-v1\nprogram {game}\nstart boot expansion-pak\n0 0x1000 0 -127\n1 0x0000 127 -128\n2 0x201a -128 127\nend 3\n"
        )
    );
}

#[test]
fn verified_direct_dat_identity_and_header_are_independent_checks() {
    let mut data = vec![0; 4096];
    data[..4].copy_from_slice(&[128, 55, 18, 64]);
    data[16..20].copy_from_slice(b"abcd");
    data[32..36].copy_from_slice(b"TEST");
    data[62] = 69;
    let row = Row {
        id: "1234".into(),
        size: "4096".into(),
        sha256: digest(&data),
        sha1: sha1(&data),
        status: "verified".into(),
        ..Row::default()
    };
    for bytes in data.as_chunks_mut::<2>().0 {
        bytes.reverse();
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), data).unwrap();
    let image = cartridge::read(file.path()).unwrap();
    let mut catalog = Catalog {
        manifest: Manifest::default(),
        rows: vec![row.clone()],
    };
    game(&catalog, &image, "1234", &raw()).unwrap();
    assert!(game(&catalog, &image, "1235", &raw()).is_err());
    for offset in [196, 228, 232] {
        let mut bad = raw();
        bad[offset] ^= 1;
        assert!(
            game(&catalog, &image, "1234", &bad)
                .unwrap_err()
                .to_string()
                .contains("disagrees")
        );
    }
    catalog.rows[0].status = "baddump".into();
    assert!(game(&catalog, &image, "1234", &raw()).is_err());
    catalog.rows[0] = Row {
        sha256: String::new(),
        ..row
    };
    assert!(game(&catalog, &image, "1234", &raw()).is_err());
}

#[test]
fn archive_labels_are_printable() {
    assert!(crate::printable("Démo 作品.m64"));
    for bad in ["\u{2067}", "\u{2028}", "\u{00a0}", "\u{ffff}", "\0"] {
        assert!(!crate::printable(bad));
    }
}
