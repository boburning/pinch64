// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{CartridgeSession, LaunchHardware};
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use zip::write::SimpleFileOptions;

pub(super) const FIXTURE: &[u8] =
    include_bytes!("../../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64");

pub(super) struct Scratch(PathBuf);

impl Scratch {
    pub(super) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "pinch64-content-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub(super) fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn archive(method: CompressionMethod, members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(method);
    for (name, bytes) in members {
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn game() -> Vec<u8> {
    let mut bytes = FIXTURE.to_vec();
    bytes[0x3c..0x40].copy_from_slice(b"EDE\x30");
    bytes[0x10..0x14].copy_from_slice(&8u32.to_be_bytes());
    bytes.extend_from_slice(&0x1000_ffff_0000_0000u64.to_be_bytes());
    bytes
}

pub(super) fn ready(path: &Path) -> CartridgeImage {
    match open(path, &AtomicBool::new(false)).unwrap() {
        Content::Ready(image) => image,
        Content::Choose(_) => panic!("a single game should be selected automatically"),
    }
}

#[test]
fn mpal_auto_keeps_memory_overrides_separate() {
    let mut bytes = game();
    bytes[0x3e] = b'B';
    for request in [None, Some(false), Some(true)] {
        let image = CartridgeImage::from_bytes(bytes.clone()).unwrap();
        let plan = LaunchHardware::for_play(&image, request, false);
        assert_eq!(plan.television_description(), "PAL-M (header destination)");
        assert_eq!(plan.hardware.expansion_pak, request.unwrap_or(true));
        let session = CartridgeSession::boot_image(image, None, plan.hardware, None).unwrap();
        assert_eq!(session.machine().observe_cpu().register(20), Some(2));
    }
}

#[test]
fn canonical_identity_hardware_and_save_match_raw_across_byte_orders() {
    let scratch = Scratch::new();
    let canonical = game();
    let expected: [u8; 32] = Sha256::digest(&canonical).into();
    let mut invalid_boot = vec![0; CARTRIDGE_ROM_MIN_BYTES];
    invalid_boot[..4].copy_from_slice(&canonical[..4]);
    for (order, method) in [1, 2, 4].into_iter().zip([
        CompressionMethod::Stored,
        CompressionMethod::Deflated,
        CompressionMethod::Deflated,
    ]) {
        let mut bytes = canonical.clone();
        for word in bytes.chunks_exact_mut(order) {
            word.reverse();
        }
        let raw = scratch.file("renamed", &bytes);
        let packed = archive(
            method,
            &[
                ("readme.txt", b"read me"),
                ("bad.z64", b"not a cart"),
                ("bad-ipl3.z64", &invalid_boot),
                ("../subdir/game", &bytes),
            ],
        );
        let zip = scratch.file("collection.bin", &packed);
        for path in [&raw, &zip] {
            let image = ready(path);
            assert_eq!(image.sha256(), expected);
            assert_eq!(image.bytes(), canonical);
            assert_eq!(image.save_capacity(), Some(32 * 1024));
            let plan = LaunchHardware::for_play(&image, None, false);
            assert_eq!(
                plan.save_board.unwrap().source,
                pinch64_core::SaveSource::Homebrew
            );
            assert!(plan.hardware.expansion_pak);
            let progress = vec![0x85; 32 * 1024];
            let session = CartridgeSession::boot_image(
                image,
                Some(progress.clone().into_boxed_slice()),
                plan.hardware,
                None,
            )
            .unwrap();
            assert_eq!(session.cartridge_sha256(), expected);
            assert!(session.hardware().expansion_pak);
            assert_eq!(session.save(), Some(progress.as_slice()));
        }
        assert_eq!(fs::read(&raw).unwrap(), bytes);
        assert_eq!(fs::read(&zip).unwrap(), packed);
        assert!(!scratch.0.join("subdir").exists());
    }
}

#[test]
fn same_header_and_board_across_archives_do_not_alias_modified_content() {
    use pinch64_core::{BootTelevision, EepromMode, FlashModel, SaveBoard, SaveDevice, SaveSource};

    let scratch = Scratch::new();
    let mut original = game();
    // Retail-style NAF header with a PAL destination. The revision
    // bits must not act as ED region-free or Expansion Pak declarations.
    original[0x3b..0x40].copy_from_slice(b"NAFP\x0e");
    let mut modified = original.clone();
    modified[0x1003] ^= 1;
    assert_ne!(Sha256::digest(&original), Sha256::digest(&modified));
    for bytes in [original, modified] {
        let identity: [u8; 32] = Sha256::digest(&bytes).into();
        for unit in [1, 2, 4] {
            let mut dump = bytes.clone();
            for chunk in dump.chunks_exact_mut(unit) {
                chunk.reverse();
            }
            let zip = archive(CompressionMethod::Deflated, &[("game", &dump)]);
            for path in [scratch.file("game", &dump), scratch.file("game.zip", &zip)] {
                let image = ready(&path);
                assert_eq!(image.sha256(), identity);
                let plan = LaunchHardware::for_play(&image, Some(false), true);
                assert_eq!(plan.requested_expansion, Some(false));
                assert_eq!(plan.expansion_use, crate::ExpansionPakUse::Unspecified);
                assert!(!plan.hardware.expansion_pak);
                assert_eq!(
                    plan.memory_description(),
                    "Expansion Pak explicitly disabled, unspecified, 4 MiB RDRAM"
                );
                assert_eq!(plan.hardware.eeprom_mode, EepromMode::Timed);
                assert_eq!(plan.television, BootTelevision::PalDestination);
                assert!(plan.joybus_clock);
                assert_eq!(
                    plan.save_board,
                    Some(SaveBoard {
                        device: SaveDevice::FlashRam(FlashModel::Mx29l1100),
                        source: SaveSource::HeaderHint,
                        bytes: 131072,
                    })
                );
                let session =
                    CartridgeSession::boot_image(image, None, plan.hardware, None).unwrap();
                assert_eq!(session.cartridge_sha256(), identity);
                assert_eq!(session.hardware(), plan.hardware);
                assert!(session.machine().uses_pal_video_clock());
                assert!(session.cartridge_clock().is_some());
                assert_eq!(session.save().unwrap().len(), 131072);
            }
        }
    }
}

#[test]
fn long_paths_keep_the_filename_and_sanitize_both_ends() {
    let prefix = format!("set\n/{}", "遊".repeat(240));
    for name in ["one", "two"] {
        let label = member_label(&format!("{prefix}/{name}\u{2028}\u{2029}\u{202e}.z64"));
        assert!(label.starts_with("set�/") && label.ends_with(&format!("/{name}���.z64")));
        assert_eq!(label.chars().count(), 241);
        assert_eq!(label.matches('…').count(), 1);
    }
    let exact = "遊".repeat(240);
    assert_eq!(member_label(&exact), exact);
}

#[test]
fn literal_revision_suffix_cannot_impersonate_a_decorated_row() {
    let mut rows = ["a", "a", "a [v1 · 00000000]"].map(|label| Member {
        ordinal: 0,
        label: label.into(),
        version: 1,
        digest: [0; 32],
    });
    rows[1].digest[0] = 1;
    rows[2].version = 2;
    distinguish_labels(&mut rows);
    assert_eq!(rows[0].label, "a [v1 · 00000000]");
    assert_eq!(rows[2].label, "a [v1 · 00000000] [v2 · 00000000]");
}

#[test]
fn duplicate_names_select_in_archive_order_and_in_place_replacement_fails() {
    let scratch = Scratch::new();
    let original = game();
    let mut revision = original.clone();
    revision[0x3f] |= 1;
    let zip_bytes = |second: &[u8]| {
        let mut packed = archive(
            CompressionMethod::Stored,
            &[("a.z64", &original), ("b.z64", second)],
        );
        for index in 0..packed.len() - 4 {
            if &packed[index..index + 5] == b"b.z64" {
                packed[index] = b'a';
            }
        }
        packed
    };
    let path = scratch.file("multiple.zip", &zip_bytes(&revision));
    let cancelled = AtomicBool::new(false);
    let choices = || match open(&path, &cancelled).unwrap() {
        Content::Choose(choices) => choices,
        Content::Ready(_) => panic!("two cartridges share a name"),
    };
    let games = choices();
    let first = crate::sha256_hex(&original);
    let second = crate::sha256_hex(&revision);
    assert_eq!(
        games.labels().collect::<Vec<_>>(),
        [
            format!("a.z64 [v48 · {}]", &first[..8]),
            format!("a.z64 [v49 · {}]", &second[..8])
        ]
    );
    assert_eq!(games.select(0, &cancelled).unwrap().bytes(), original);
    assert_eq!(choices().select(1, &cancelled).unwrap().bytes(), revision);
    assert!(matches!(
        choices().select(2, &cancelled),
        Err(Error::UnknownSelection)
    ));
    let games = choices();
    let replacement = zip_bytes(&original);
    assert_eq!(replacement.len() as u64, fs::metadata(&path).unwrap().len());
    fs::write(&path, &replacement).unwrap();
    assert!(matches!(games.select(1, &cancelled), Err(Error::Changed)));
    assert_eq!(fs::read(&path).unwrap(), replacement);
}

#[test]
fn selection_rejects_byte_order_changes_even_when_the_canonical_game_is_identical() {
    let scratch = Scratch::new();
    let original = game();
    let mut swapped = original.clone();
    for word in swapped.as_chunks_mut::<2>().0 {
        word.reverse();
    }
    let cancelled = AtomicBool::new(false);
    let pair = |bytes: &[u8]| {
        archive(
            CompressionMethod::Stored,
            &[("first", &original), ("second", bytes)],
        )
    };
    for (before, after) in [(&original, &swapped), (&swapped, &original)] {
        let path = scratch.file("games.zip", &pair(before));
        let Content::Choose(choices) = open(&path, &cancelled).unwrap() else {
            panic!("both members have supported boot code");
        };
        // Same lengths and fresh CRCs. Only the selected source digest changed.
        fs::write(&path, pair(after)).unwrap();
        assert!(matches!(choices.select(1, &cancelled), Err(Error::Changed)));
    }
}

#[test]
fn fails_closed_for_corrupt_or_unsupported_archives_and_bounds_file_size() {
    let scratch = Scratch::new();
    let original = game();
    let packed = archive(CompressionMethod::Stored, &[("cart", &original)]);
    let load = |data: &[u8]| open(&scratch.file("game", data), &AtomicBool::new(false));
    assert!(matches!(
        load(&packed[..packed.len() - 4]),
        Err(Error::Archive(_))
    ));
    let mut corrupt = packed.clone();
    // The writer's payload region starts with the fixture's four-byte PI word.
    let start = corrupt
        .windows(4)
        .position(|bytes| bytes == &original[..4])
        .unwrap();
    corrupt[start + original.len() - 1] ^= 1;
    assert!(matches!(load(&corrupt), Err(Error::Archive(_))));
    assert!(matches!(
        load(&archive(
            CompressionMethod::Stored,
            &[("cart.z64", &packed)]
        )),
        Err(Error::NoGame)
    ));
    assert!(matches!(
        load(b"7z\xbc\xaf\x27\x1c"),
        Err(Error::Archive(_))
    ));
    assert!(matches!(
        load(b"\x1f\x8b\x08\0\0\0"),
        Err(Error::Unsupported(_))
    ));
    let huge = scratch.file("oversize", &packed);
    File::options()
        .write(true)
        .open(&huge)
        .unwrap()
        .set_len(ARCHIVE_LIMIT + 1)
        .unwrap();
    assert!(matches!(
        open(&huge, &AtomicBool::new(false)),
        Err(Error::Limit(_))
    ));

    let encrypted = {
        use zip::unstable::write::FileOptionsExt;
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .with_deprecated_encryption(b"password")
            .unwrap();
        writer.start_file("cart", options).unwrap();
        writer.write_all(&original).unwrap();
        writer.finish().unwrap().into_inner()
    };
    assert!(matches!(load(&encrypted), Err(Error::Unsupported(_))));
}

#[test]
fn limits_and_cancellation_apply_before_and_during_reads() {
    struct Cancelling<'a>(&'a AtomicBool);
    impl Read for Cancelling<'_> {
        fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
            self.0.store(true, Ordering::Relaxed);
            data.fill(0);
            Ok(data.len())
        }
    }
    let cancelled = AtomicBool::new(false);
    assert!(matches!(
        hash_member(
            &mut Cancelling(&cancelled),
            &[0; 4],
            2 * CHUNK as u64,
            0,
            Control::new(&cancelled)
        ),
        Err(Error::Cancelled)
    ));
    assert!(matches!(
        open(Path::new("not-opened"), &cancelled),
        Err(Error::Cancelled)
    ));
    let expired = Control {
        cancel: &AtomicBool::new(false),
        deadline: Instant::now(),
        boot_code: BootCode::Accepted,
    };
    assert!(matches!(
        hash_member(&mut io::empty(), &[0; 4], 8, 0, expired),
        Err(Error::Limit(_))
    ));
    let mut remaining = EXPANSION_LIMIT;
    charge(&mut remaining, ROM_LIMIT).unwrap();
    charge(&mut remaining, ROM_LIMIT).unwrap();
    assert!(matches!(charge(&mut remaining, 1), Err(Error::Limit(_))));
}

#[test]
fn member_framing_requires_the_whole_deflate_stream_and_matching_descriptor() {
    let scratch = Scratch::new();
    let bytes = game();
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut writer = zip::ZipWriter::new_stream(Vec::new());
    writer.start_file("cart.z64", options).unwrap();
    writer.write_all(&bytes).unwrap();
    let packed = writer.finish().unwrap().into_inner();
    let path = scratch.file("streamed.zip", &packed);
    assert_eq!(ready(&path).bytes(), bytes);

    let mut corrupt = packed.clone();
    let descriptor = corrupt
        .windows(4)
        .position(|bytes| bytes == b"PK\x07\x08")
        .unwrap();
    corrupt[descriptor + 4] ^= 1;
    fs::write(&path, corrupt).unwrap();
    let cancel = AtomicBool::new(false);
    assert!(matches!(open(&path, &cancel), Err(Error::Archive(_))));

    let compressed = &packed[30 + "cart.z64".len()..descriptor];
    for bytes in [
        &compressed[..compressed.len() - 1],
        &[compressed, &[0]].concat(),
    ] {
        let mut reader = ExactDeflate {
            input: bytes,
            decoder: Decompress::new(false),
            compressed: bytes.len() as u64,
            finished: false,
        };
        assert!(reader.read_to_end(&mut Vec::new()).is_err());
    }
}

#[test]
fn incomplete_directory_cannot_hide_a_second_game() {
    let scratch = Scratch::new();
    let bytes = game();
    let mut zip = archive(CompressionMethod::Stored, &[("a", &bytes), ("b", &bytes)]);
    let end = zip.len() - 22;
    assert_eq!(&zip[end..end + 4], b"PK\x05\x06");
    zip[end + 8..end + 12].copy_from_slice(&[1, 0, 1, 0]);
    let path = scratch.file("undercount.zip", &zip);
    assert!(matches!(
        open(&path, &AtomicBool::new(false)),
        Err(Error::Archive(_))
    ));
    let mut invalid_boot = vec![0; CARTRIDGE_ROM_MIN_BYTES];
    invalid_boot[..4].copy_from_slice(&bytes[..4]);
    let path = scratch.file("invalid.z64", &invalid_boot);
    assert!(matches!(
        open(&path, &AtomicBool::new(false)),
        Err(Error::Boot(_))
    ));
}

#[test]
fn a_full_local_timestamp_with_only_the_modified_flag_opens() {
    let scratch = Scratch::new();
    let bytes = game();
    let name = "cart.z64";
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::FullFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .with_extended_timestamp(Some(1), Some(2), Some(3))
        .unwrap();
    writer.start_file(name, options).unwrap();
    writer.write_all(&bytes).unwrap();
    let mut packed = writer.finish().unwrap().into_inner();

    // Some writers leave space for all three times but flag only one.
    // The local header is 30 bytes, then the name and the 0x5455 field.
    let extra = 30 + name.len();
    assert_eq!(&packed[extra..extra + 5], b"UT\x0d\0\x07");
    packed[extra + 4] = 1;
    let path = scratch.file("times.zip", &packed);
    assert_eq!(ready(&path).bytes(), bytes);
    assert_eq!(fs::read(&path).unwrap(), packed);

    // Local and central names must still agree.
    packed[30] = b'x';
    let path = scratch.file("different.zip", &packed);
    assert!(matches!(
        open(&path, &AtomicBool::new(false)),
        Err(Error::Archive(_))
    ));
}

#[test]
fn zip_footer_signatures_in_stored_cartridge_bytes_are_data() {
    let scratch = Scratch::new();
    let mut bytes = game();
    bytes.extend_from_slice(b"PK\x06\x07");
    bytes.extend_from_slice(&[0; 16]);
    bytes.extend_from_slice(b"PK\x05\x06");
    bytes.extend_from_slice(&[0; 20]);

    let packed = archive(CompressionMethod::Stored, &[("cart.z64", &bytes)]);
    let path = scratch.file("stored.zip", &packed);
    assert_eq!(ready(&path).bytes(), bytes);
}

#[test]
fn a_real_zip64_directory_is_still_unsupported() {
    let scratch = Scratch::new();
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer.set_raw_zip64_extensible_data_sector(Box::new([]));
    writer
        .start_file("cart.z64", SimpleFileOptions::default())
        .unwrap();
    writer.write_all(&game()).unwrap();
    let packed = writer.finish().unwrap().into_inner();
    let path = scratch.file("zip64.zip", &packed);
    assert!(matches!(
        open(&path, &AtomicBool::new(false)),
        Err(Error::Unsupported("ZIP64 directories are unsupported"))
    ));
}

#[test]
fn the_footer_snapshot_covers_the_earliest_locator_the_reader_can_probe() {
    let scratch = Scratch::new();
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .set_raw_comment(vec![b'x'; usize::from(u16::MAX)].into_boxed_slice())
        .unwrap();
    writer
        .start_file("cart.z64", SimpleFileOptions::default())
        .unwrap();
    writer.write_all(&game()).unwrap();
    let packed = writer.finish().unwrap().into_inner();
    let path = scratch.file("long-comment.zip", &packed);
    let mut file = File::open(path).unwrap();
    let cancelled = AtomicBool::new(false);
    let mut source = Source {
        file: &mut file,
        len: packed.len() as u64,
        position: 0,
        input_left: packed.len() as u64,
        control: Control::new(&cancelled),
        footer: Vec::new(),
    };
    let (footer, _, entries) = read_footer(&mut source).unwrap();
    assert_eq!(entries, 1);
    // The pinned reader's EOCD search includes its Rust struct and magic
    // beyond the 64 KiB comment range. The locator is 20 bytes earlier.
    let needed = (1 << 16) + size_of::<Zip32CentralDirectoryEnd>() + 4 + 20;
    assert!(footer.ends_with(&packed[packed.len() - needed..]));
}

#[test]
fn unrelated_member_cannot_overlap_a_cartridge() {
    let scratch = Scratch::new();
    let mut zip = archive(
        CompressionMethod::Stored,
        &[("info", b"read me"), ("cart", &game())],
    );
    let end = zip.len() - 22;
    let first = u32::from_le_bytes(zip[end + 16..end + 20].try_into().unwrap()) as usize;
    // Both headers now claim that the small text entry's stored data extends
    // across the following local header.
    zip[18..22].copy_from_slice(&50u32.to_le_bytes());
    zip[first + 20..first + 24].copy_from_slice(&50u32.to_le_bytes());
    let path = scratch.file("overlap.zip", &zip);
    assert!(matches!(
        open(&path, &AtomicBool::new(false)),
        Err(Error::Archive(_))
    ));
}

/// A 32 KiB Game Boy ROM with RAM and a battery, filled with `fill` after
/// the header so that two cartridges differ.
fn game_boy(fill: u8) -> Vec<u8> {
    let mut rom = vec![fill; 0x8000];
    rom[0x100..0x150].fill(0);
    rom[0x134..0x13b].copy_from_slice(b"PINCH64");
    rom[0x147] = 0x03;
    rom[0x149] = 2;
    rom[0x14d] = rom[0x134..=0x14c]
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_sub(*byte).wrapping_sub(1));
    rom
}

#[test]
fn a_game_boy_rom_opens_raw_or_as_the_one_cartridge_in_a_zip() {
    let scratch = Scratch::new();
    let rom = game_boy(0x11);
    let open = |path: &Path| open_game_boy(path, &AtomicBool::new(false));
    assert_eq!(open(&scratch.file("raw.gb", &rom)).unwrap(), rom);
    // Other members, an N64 game included, are passed over.
    for method in [CompressionMethod::Stored, CompressionMethod::Deflated] {
        let zip = archive(
            method,
            &[
                ("readme.txt", b"notes"),
                ("game.z64", &game()),
                ("game.gbc", &rom),
            ],
        );
        assert_eq!(open(&scratch.file("one.zip", &zip)).unwrap(), rom);
    }

    let two = archive(
        CompressionMethod::Deflated,
        &[("a.gb", &rom), ("b.gb", &game_boy(0x22))],
    );
    assert!(matches!(
        open(&scratch.file("two.zip", &two)),
        Err(Error::Unsupported(reason)) if reason.contains("more than one")
    ));
    // A 32 KiB battery save can look like a cartridge but for its checksum.
    let mut save = vec![0; 0x8000];
    save[0x147] = 0x03;
    save[0x149] = 2;
    let with_save = archive(
        CompressionMethod::Deflated,
        &[("game.sav", &save), ("game.gb", &rom), ("dir/", b"")],
    );
    assert_eq!(
        open(&scratch.file("with-save.zip", &with_save)).unwrap(),
        rom
    );
    let none = archive(CompressionMethod::Stored, &[("game.z64", &game())]);
    assert!(matches!(
        open(&scratch.file("none.zip", &none)),
        Err(Error::Unsupported(reason)) if reason.contains("no supported Game Boy")
    ));

    // Never the archive itself as a cartridge.
    let packed = include_bytes!("fixtures/stored.7z");
    assert!(matches!(
        open(&scratch.file("rom.gb", packed)),
        Err(Error::Unsupported(reason)) if reason.contains("7z")
    ));

    // A damaged member is refused, not passed over.
    let mut damaged = archive(CompressionMethod::Stored, &[("game.gb", &rom)]);
    let at = damaged.windows(4).position(|w| w == [0x11; 4]).unwrap();
    damaged[at] ^= 1;
    assert!(matches!(
        open(&scratch.file("damaged.zip", &damaged)),
        Err(Error::Archive(_))
    ));
    let large = vec![0; GAME_BOY_ROM_LIMIT + 1];
    assert!(matches!(
        open(&scratch.file("large.gb", &large)),
        Err(Error::Limit(_))
    ));
}

#[test]
fn a_patched_game_has_its_own_identity_and_its_files_stay_as_they_are() {
    // A patch that none of this code wrote. See the fixture's README.
    let rom =
        include_bytes!("../../../pinch64-headless/tests/fixtures/libdragon-overlay/overlay.z64");
    let bps =
        include_bytes!("../../../pinch64-headless/tests/fixtures/libdragon-overlay/patched.bps");
    let scratch = Scratch::new();
    let running = AtomicBool::new(false);
    let ready = |path: &Path| {
        let Content::Ready(image) = open(path, &running).unwrap() else {
            panic!("expected one game");
        };
        image
    };
    let game = scratch.file("game.z64", rom);
    let patch = scratch.file("game.bps", bps);
    let original = ready(&game);
    let (result, digest) = patched(&original, &patch, &running).unwrap();
    assert_eq!(digest[..], Sha256::digest(fs::read(&patch).unwrap())[..]);
    assert_eq!(
        crate::sha256_hex(result.bytes()),
        "a527865b0c2ef69f5c83890067ff77821ac9266354f570730bd915a753efd8fe"
    );
    assert!(result.save_board().is_some() && original.save_board().is_none());
    // The same game from a byte-swapped file.
    let mut swapped = rom.to_vec();
    for pair in swapped.as_chunks_mut::<2>().0 {
        pair.swap(0, 1);
    }
    let swapped = ready(&scratch.file("game.v64", &swapped));
    let (again, _) = patched(&swapped, &patch, &running).unwrap();
    assert_eq!(again.sha256(), result.sha256());
    assert_eq!(fs::read(&game).unwrap(), rom);
    assert_eq!(fs::read(&patch).unwrap(), bps);

    let other = ready(&scratch.file("other.z64", FIXTURE));
    let refused = |image: &CartridgeImage, patch: &Path| patched(image, patch, &running).err();
    assert!(matches!(refused(&other, &patch), Some(Error::OtherPatch)));
    let cut = scratch.file("cut.bps", &bps[..bps.len() - 1]);
    for unusable in [&cut, &game, &scratch.0, &scratch.0.join("gone.bps")] {
        assert!(
            matches!(refused(&original, unusable), Some(Error::Patch(_))),
            "{unusable:?}"
        );
    }
    let cancelled = AtomicBool::new(true);
    assert!(matches!(
        patched(&original, &patch, &cancelled),
        Err(Error::Cancelled)
    ));
}

#[test]
fn changed_boot_code_opens_only_to_play_and_only_where_there_is_no_other_game() {
    let scratch = Scratch::new();
    let running = AtomicBool::new(false);
    let good = game();
    let mut hack = game();
    // After the end of the IPL3's code.
    hack[0xf80] ^= 1;
    let stored = |members: &[(&str, &[u8])]| archive(CompressionMethod::Stored, members);
    let only = |path: &Path| match open_to_play(path, &running).unwrap() {
        Content::Ready(image) => image,
        Content::Choose(_) => panic!("expected one game"),
    };

    let raw = scratch.file("hack.z64", &hack);
    assert!(matches!(open(&raw, &running), Err(Error::Boot(_))));
    let image = only(&raw);
    assert_eq!(image.sha256()[..], Sha256::digest(&hack)[..]);
    assert_eq!(fs::read(&raw).unwrap(), hack);

    let one = scratch.file("one.zip", &stored(&[("readme", b"hi"), ("hack", &hack)]));
    assert!(matches!(open(&one, &running), Err(Error::NoGame)));
    assert_eq!(only(&one).sha256(), image.sha256());

    // An archive with an ordinary game opens as it does without the hack.
    let mixed = scratch.file("mixed.zip", &stored(&[("hack", &hack), ("good", &good)]));
    assert_eq!(only(&mixed).sha256()[..], Sha256::digest(&good)[..]);

    let mut second = hack.clone();
    second[0x3f] = 1;
    let two = scratch.file("two.zip", &stored(&[("a", &hack), ("b", &second)]));
    let Content::Choose(choices) = open_to_play(&two, &running).unwrap() else {
        panic!("expected a choice");
    };
    assert_eq!(choices.labels().count(), 2);
    let chosen = choices.select(1, &running).unwrap();
    assert_eq!(chosen.sha256()[..], Sha256::digest(&second)[..]);

    // What is no cartridge stays refused.
    let text = scratch.file("text.zip", &stored(&[("readme", b"hi")]));
    assert!(matches!(open_to_play(&text, &running), Err(Error::NoGame)));
    let short = scratch.file("short.z64", &hack[..0x800]);
    assert!(matches!(
        open_to_play(&short, &running),
        Err(Error::Image(_))
    ));

    // A patch that changes the boot code makes a game to play.
    let original = ready(&scratch.file("good.z64", &good));
    let patch = scratch.file("hack.bps", &bps(&good, &hack));
    let (made, _) = patched(&original, &patch, &running).unwrap();
    assert_eq!(made.sha256(), image.sha256());
}

/// A BPS patch that holds the whole result.
fn bps(source: &[u8], target: &[u8]) -> Vec<u8> {
    fn number(bytes: &mut Vec<u8>, mut value: usize) {
        while value > 0x7f {
            bytes.push((value & 0x7f) as u8);
            value = (value >> 7) - 1;
        }
        bytes.push(value as u8 | 0x80);
    }
    let mut bytes = b"BPS1".to_vec();
    for value in [source.len(), target.len(), 0, ((target.len() - 1) << 2) | 1] {
        number(&mut bytes, value);
    }
    bytes.extend(target);
    bytes.extend(crc32fast::hash(source).to_le_bytes());
    bytes.extend(crc32fast::hash(target).to_le_bytes());
    bytes.extend(crc32fast::hash(&bytes).to_le_bytes());
    bytes
}

#[test]
fn only_the_system_reports_a_failure_to_read() {
    assert!(decoded(io::Error::from_raw_os_error(5)).is_transient());
    assert!(!decoded(io::Error::other("bad data")).is_transient());

    // A member that starts at 2^63, which the system refuses to seek to.
    let rom = game();
    let mut bytes = archive(CompressionMethod::Stored, &[("cart", &rom)]);
    let entry = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    let end = bytes.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
    let extra = [&[1, 0, 8, 0][..], &(1u64 << 63).to_le_bytes()].concat();
    let size = (end - entry + extra.len()) as u32;
    bytes[end + 12..end + 16].copy_from_slice(&size.to_le_bytes());
    bytes[entry + 30..entry + 32].copy_from_slice(&12u16.to_le_bytes());
    bytes[entry + 42..entry + 46].fill(0xff);
    bytes.splice(entry + 50..entry + 50, extra);
    let scratch = Scratch::new();
    let error = open(&scratch.file("game.zip", &bytes), &AtomicBool::new(false)).err();
    assert!(matches!(error, Some(Error::Archive(_))), "{error:?}");
}

#[test]
fn seeded_reader_short_games_archives_and_patches() {
    let scratch = Scratch::new();
    let running = AtomicBool::new(false);
    let canonical = game();
    let zip = archive(CompressionMethod::Deflated, &[("game.z64", &canonical)]);
    let seven = include_bytes!("fixtures/separate.7z");
    let patch = bps(&canonical, &canonical);
    let original = scratch.file("source.z64", &canonical);
    let source = ready(&original);
    let complete = scratch.file("complete.bps", &patch);
    assert_eq!(
        patched(&source, &complete, &running).unwrap().0.bytes(),
        canonical
    );
    let gb = game_boy(0x11);
    let ram = vec![0x5a; 8192];
    let mount = crate::game_boy_save::mount;
    assert_eq!(
        mount(gb.clone().into(), Some(&ram))
            .unwrap()
            .save()
            .unwrap(),
        ram
    );
    for sample in crate::reader_cases::samples() {
        for unit in [1, 2, 4] {
            let mut raw = canonical.clone();
            for word in raw.chunks_exact_mut(unit) {
                word.reverse();
            }
            let path = scratch.file("dump", &raw);
            assert_eq!(ready(&path).bytes(), canonical);
            raw.truncate(sample % CARTRIDGE_ROM_MIN_BYTES);
            fs::write(&path, &raw).unwrap();
            assert!(matches!(open(&path, &running), Err(Error::Image(_))));
            assert_eq!(fs::read(path).unwrap(), raw);
        }
        for bytes in [&zip[..], &seven[..]] {
            let short = &bytes[..sample % bytes.len()];
            let path = scratch.file("archive", short);
            assert!(matches!(
                open(&path, &running),
                Err(Error::Image(_) | Error::Archive(_) | Error::Unsupported(_) | Error::NoGame)
            ));
            assert_eq!(fs::read(path).unwrap(), short);
        }
        let short = &patch[..sample % patch.len()];
        let path = scratch.file("game.bps", short);
        assert!(matches!(
            patched(&source, &path, &running),
            Err(Error::Patch(_))
        ));
        assert_eq!(fs::read(path).unwrap(), short);
        let mut other = canonical.clone();
        other[CARTRIDGE_ROM_MIN_BYTES + sample % 8] ^= 1;
        let image = CartridgeImage::from_bytes(other).unwrap();
        assert!(matches!(
            patched(&image, &complete, &running),
            Err(Error::OtherPatch)
        ));
        assert_eq!(fs::read(&complete).unwrap(), patch);
        assert_eq!(fs::read(&original).unwrap(), canonical);

        let path = scratch.file("cart.gb", &gb[..sample % gb.len()]);
        let bytes = open_game_boy(&path, &running).unwrap();
        assert!(mount(bytes.into(), Some(&ram)).is_err());
        assert_eq!(fs::read(path).unwrap(), gb[..sample % gb.len()]);
        assert!(mount(gb.clone().into(), Some(&ram[..sample % ram.len()])).is_err());
    }
}

#[test]
fn seeded_reader_disk_lengths_match_the_sdk_header() {
    // Type 0, one ROM block of 85 sectors of 232 bytes, no RAM.
    let mut disk = vec![0; 0x200 + 85 * 232];
    disk[0x1c] = 0x80;
    disk[0xe2..0xe6].fill(0xff);
    assert!(pinch64_core::DiskImage::from_dump(&disk).is_ok());
    for sample in crate::reader_cases::samples() {
        let mut bad = disk.clone();
        bad[0xe0..0xe2].copy_from_slice(&(sample as u16).max(1).to_be_bytes());
        assert!(matches!(
            pinch64_core::DiskImage::from_dump(&bad),
            Err(pinch64_core::DiskImageError::D64)
        ));
    }
}
