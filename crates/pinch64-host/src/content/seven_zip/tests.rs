// SPDX-License-Identifier: GPL-3.0-or-later

//! `fixtures/` holds archives that 7-Zip made. The damaged and hostile ones
//! are built here around the same compressed streams.

use super::*;
use crate::content::tests::{FIXTURE, Scratch, ready};

const SOLID: &[u8] = include_bytes!("../fixtures/solid.7z");
const SEPARATE: &[u8] = include_bytes!("../fixtures/separate.7z");
const STORED: &[u8] = include_bytes!("../fixtures/stored.7z");
const FILTERED: &[u8] = include_bytes!("../fixtures/filtered.7z");
const FILTERED_GAME: &[u8] = include_bytes!("../fixtures/filtered-game.7z");
const MIXED: &[u8] = include_bytes!("../fixtures/mixed.7z");
const UNREADABLE_GAME: &[u8] = include_bytes!("../fixtures/unreadable-game.7z");
const PASSWORD: &[u8] = include_bytes!("../fixtures/password.7z");

const COPY: &[u8] = &[0x01, 0x00];
static RUNNING: AtomicBool = AtomicBool::new(false);

fn game(version: u8) -> Vec<u8> {
    let mut bytes = FIXTURE.to_vec();
    bytes[0x3f] = version;
    bytes.extend((0..=255).cycle().take(4096));
    bytes
}

fn load(bytes: &[u8]) -> Result<Content, Error> {
    super::super::open(&Scratch::new().file("game.7z", bytes), &RUNNING)
}

#[track_caller]
fn refused(bytes: &[u8]) -> Error {
    match load(bytes) {
        Err(error) => error,
        Ok(_) => panic!("the archive should be refused"),
    }
}

fn number(value: u64) -> Vec<u8> {
    [&[0xff], &value.to_le_bytes()[..]].concat()
}

/// An archive with this data and plain header, whose checksums are right.
fn sealed(data: &[u8], header: &[u8]) -> Vec<u8> {
    let mut position = Vec::new();
    position.extend((data.len() as u64).to_le_bytes());
    position.extend((header.len() as u64).to_le_bytes());
    position.extend(crc32fast::hash(header).to_le_bytes());
    let mut bytes = b"7z\xbc\xaf\x27\x1c\x00\x04".to_vec();
    bytes.extend(crc32fast::hash(&position).to_le_bytes());
    bytes.extend(position);
    bytes.extend(data);
    bytes.extend(header);
    bytes
}

/// The header of one file in one block, from its coder and sizes.
fn header(coder: &[u8], packed: u64, size: u64, crc: Option<u32>) -> Vec<u8> {
    let mut bytes = vec![id::HEADER, id::MAIN_STREAMS];
    bytes.extend(streams(0, coder, packed, size, crc));
    bytes.extend([id::END, id::FILES, 1]);
    bytes.extend([id::NAMES, 5, 0, b'g', 0, 0, 0, id::END, id::END]);
    bytes
}

/// The part about that block, up to an optional list of its members.
fn streams(start: u64, coder: &[u8], packed: u64, size: u64, crc: Option<u32>) -> Vec<u8> {
    let mut bytes = vec![id::PACK_INFO];
    bytes.extend(number(start));
    bytes.extend([1, id::SIZE]);
    bytes.extend(number(packed));
    bytes.extend([id::END, id::UNPACK_INFO, id::FOLDER, 1, 0, 1]);
    bytes.extend(coder);
    bytes.push(id::UNPACK_SIZE);
    bytes.extend(number(size));
    if let Some(crc) = crc {
        bytes.extend([id::CRC, 1]);
        bytes.extend(crc.to_le_bytes());
    }
    bytes.push(id::END);
    bytes
}

/// The packed stream of a block, its coder and what it holds.
fn stream(archive: &[u8], block: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let scratch = Scratch::new();
    let mut file = File::open(scratch.file("archive", archive)).unwrap();
    let mut source = source(&mut file, archive.len() as u64, Control::new(&RUNNING));
    let block = read_header(&mut source).unwrap().swap_remove(block);
    let mut plain = vec![0; block.size as usize];
    let mut decoder = Decoder::new(&block, &mut source).unwrap();
    decoder.read_exact(&mut plain).unwrap();
    decoder.finish().unwrap();
    let packed = block.packed.start as usize..block.packed.end as usize;
    (archive[packed].to_vec(), coder(block.method), plain)
}

fn coder(method: Method) -> Vec<u8> {
    match method {
        Method::Lzma {
            properties,
            dictionary,
        } => {
            let dictionary = dictionary.to_le_bytes();
            [&[0x23, 3, 1, 1, 5, properties], &dictionary[..]].concat()
        }
        // 16 KiB, the most in the fixtures.
        Method::Lzma2 { .. } => vec![0x21, 0x21, 1, 4],
        _ => panic!("expected an LZMA stream"),
    }
}

fn ready_bytes(archive: &[u8]) -> Vec<u8> {
    let scratch = Scratch::new();
    ready(&scratch.file("game", archive)).bytes().to_vec()
}

#[test]
fn a_game_in_a_7z_is_the_same_game() {
    let raw = CartridgeImage::from_bytes(game(1)).unwrap();
    let scratch = Scratch::new();
    // A filtered block without a game does not matter.
    for bytes in [SEPARATE, STORED, FILTERED] {
        // Content decides, not the name.
        let path = scratch.file("game.zip", bytes);
        let image = ready(&path);
        assert_eq!(image.sha256(), raw.sha256());
        assert_eq!(image.bytes(), raw.bytes());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn a_solid_archive_lists_its_games_and_opens_the_chosen_one() {
    let scratch = Scratch::new();
    let path = scratch.file("games.7z", SOLID);
    let choices = || match super::super::open(&path, &RUNNING).unwrap() {
        Content::Choose(choices) => choices,
        Content::Ready(_) => panic!("two games need a choice"),
    };
    let labels: Vec<_> = choices().labels().map(str::to_owned).collect();
    assert_eq!(labels, ["set/first.z64", "set/二.v64"]);
    // The same in one block, and in one each beside a block of another kind.
    for archive in [SOLID, MIXED] {
        fs::write(&path, archive).unwrap();
        for (row, version) in [(0, 1), (1, 2)] {
            let image = choices().select(row, &RUNNING).unwrap();
            assert_eq!(image.bytes(), game(version));
        }
    }
    assert!(matches!(
        choices().select(2, &RUNNING),
        Err(Error::UnknownSelection)
    ));
    let cancelled = AtomicBool::new(true);
    assert!(matches!(
        choices().select(1, &cancelled),
        Err(Error::Cancelled)
    ));

    // The file is still open, but no longer holds what was listed.
    let waiting = choices();
    fs::write(&path, &SOLID[..100]).unwrap();
    assert!(waiting.select(1, &RUNNING).is_err());
}

#[test]
fn damage_never_opens_another_game() {
    let first = CartridgeImage::from_bytes(game(1)).unwrap().sha256();
    for (bytes, solid) in [(STORED, false), (SEPARATE, false), (SOLID, true)] {
        // The minor version, at 7, has no checksum and changes nothing.
        for at in (0..bytes.len()).filter(|at| *at != 7 && (*at < 64 || at % 5 == 0)) {
            let mut damaged = bytes.to_vec();
            damaged[at] ^= 0x10;
            match load(&damaged) {
                Err(_) => {}
                // Damage to the notes, which are apart from the game.
                Ok(Content::Ready(image)) => {
                    assert!(!solid && image.sha256() == first, "byte {at}");
                }
                Ok(Content::Choose(_)) => panic!("byte {at}"),
            }
        }
        for len in (0..bytes.len()).step_by(17) {
            refused(&bytes[..len]);
        }
        refused(&[bytes, &[0]].concat());
    }
    // Every byte of the game's own stream matters.
    let (packed, coder, plain) = stream(SEPARATE, 1);
    let end = header(
        &coder,
        packed.len() as u64,
        8192,
        Some(crc32fast::hash(&plain)),
    );
    assert_eq!(ready_bytes(&sealed(&packed, &end)), plain);
    for at in 0..packed.len() {
        let mut damaged = packed.clone();
        damaged[at] ^= 1;
        refused(&sealed(&damaged, &end));
    }
}

#[test]
fn a_stream_must_end_exactly_where_the_header_says() {
    // A checksum of the right bytes does not excuse a wrong end.
    for (packed, coder, plain) in [stream(SEPARATE, 1), stream(FILTERED, 0)] {
        assert_eq!(plain, game(1));
        let pack = |data: &[u8], plain: &[u8]| {
            let crc = Some(crc32fast::hash(plain));
            sealed(
                data,
                &header(&coder, data.len() as u64, plain.len() as u64, crc),
            )
        };
        assert_eq!(ready_bytes(&pack(&packed, &plain)), plain);
        let extra = [&packed[..], &[0]].concat();
        let short = &packed[..packed.len() - 1];
        for damaged in [
            pack(&extra, &plain),
            pack(short, &plain),
            // More comes out than the header says, or less.
            pack(&packed, &plain[..8188]),
            pack(short, &plain[..8188]),
            pack(&packed, &[&plain[..], &[0; 4]].concat()),
        ] {
            assert!(matches!(refused(&damaged), Error::Archive(_)));
        }
    }
    let rom = game(1);
    let crc = Some(crc32fast::hash(&rom));
    assert_eq!(
        ready_bytes(&sealed(&rom, &header(COPY, 8192, 8192, crc))),
        rom
    );
    let long = [&rom[..], &[0; 4]].concat();
    refused(&sealed(&long, &header(COPY, 8196, 8192, crc)));
}

#[test]
fn a_game_and_a_compressed_header_need_checksums() {
    let rom = game(1);
    let archive = sealed(&rom, &header(COPY, 8192, 8192, None));
    assert!(matches!(refused(&archive), Error::Archive(_)));

    let plain = header(COPY, 8192, 8192, Some(crc32fast::hash(&rom)));
    let encoded = |crc: Option<u32>| {
        // The stored header follows the game.
        let size = plain.len() as u64;
        let mut encoded = vec![id::ENCODED_HEADER];
        encoded.extend(streams(8192, COPY, size, size, crc));
        encoded.push(id::END);
        sealed(&[&rom[..], &plain].concat(), &encoded)
    };
    let crc = crc32fast::hash(&plain);
    assert_eq!(ready_bytes(&encoded(Some(crc))), rom);
    for crc in [None, Some(!crc)] {
        assert!(matches!(refused(&encoded(crc)), Error::Archive(_)));
    }
}

#[test]
fn a_compressed_header_must_end_exactly_too() {
    let at = 32 + u64::from_le_bytes(SOLID[12..20].try_into().unwrap()) as usize;
    let encoded = SOLID[at..].strip_prefix(&[id::ENCODED_HEADER]).unwrap();
    let block = Header(encoded).streams(at as u64).unwrap().remove(0);
    let crc = block.members[0].crc;
    let start = block.packed.start - 32;
    let archive = |extra: &[u8], size| {
        let packed = block.packed.end - block.packed.start + extra.len() as u64;
        let coder = coder(block.method);
        let mut encoded = vec![id::ENCODED_HEADER];
        encoded.extend(streams(start, &coder, packed, size, crc));
        encoded.push(id::END);
        sealed(&[&SOLID[32..at], extra].concat(), &encoded)
    };
    assert!(matches!(
        load(&archive(&[], block.size)),
        Ok(Content::Choose(_))
    ));
    for damaged in [archive(&[0], block.size), archive(&[], block.size + 1)] {
        assert!(matches!(refused(&damaged), Error::Archive(_)));
    }
}

#[test]
fn a_header_is_checked_before_it_is_trusted() {
    let rom = game(1);
    let limited = |bytes: &[u8]| assert!(matches!(refused(bytes), Error::Limit(_)));
    let damaged = |bytes: &[u8]| assert!(matches!(refused(bytes), Error::Archive(_)));

    let huge = u64::MAX;
    damaged(&sealed(&rom, &header(COPY, huge, 8192, Some(0))));
    damaged(&sealed(&rom, &header(COPY, 8193, 8193, Some(0))));
    // A game whose last bytes are the header itself, with the right checksum.
    let data = &rom[..8188];
    let crc =
        crc32fast::hash(&[data, &[id::HEADER, id::MAIN_STREAMS, id::PACK_INFO, 0xff]].concat());
    damaged(&sealed(data, &header(COPY, 8192, 8192, Some(crc))));
    // 4 GiB of dictionary for a block that could use it, and for one that can't.
    let lzma = [0x23, 3, 1, 1, 5, 0x5d, 0xff, 0xff, 0xff, 0xff];
    limited(&sealed(&rom, &header(&lzma, 8192, 1 << 40, Some(0))));
    damaged(&sealed(&rom, &header(&lzma, 8192, 8192, Some(0))));
    limited(&sealed(
        &rom,
        &header(&[0x21, 0x21, 1, 40], 8192, 1 << 40, Some(0)),
    ));
    damaged(&sealed(
        &rom,
        &header(&[0x21, 0x21, 1, 41], 8192, 8192, Some(0)),
    ));
    // It starts like a game, and says it is larger than any cartridge.
    let (packed, coder, _) = stream(SEPARATE, 1);
    let over = header(&coder, packed.len() as u64, ROM_LIMIT + 4, Some(0));
    limited(&sealed(&packed, &over));
    limited(&sealed(&[], &vec![id::HEADER; HEADER_LIMIT as usize + 1]));

    let count = number(ENTRY_LIMIT as u64 + 1);
    let files = [&[id::HEADER, id::FILES], &count[..]].concat();
    limited(&sealed(&[], &files));
    let blocks = [
        &[id::HEADER, id::MAIN_STREAMS, id::UNPACK_INFO, id::FOLDER],
        &count[..],
    ];
    limited(&sealed(&[], &blocks.concat()));

    // Every header that stops early, and one that goes on.
    let whole = header(COPY, 8192, 8192, Some(crc32fast::hash(&rom)));
    for len in 1..whole.len() {
        damaged(&sealed(&rom, &whole[..len]));
    }
    damaged(&sealed(&rom, &[&whole[..], &[0]].concat()));
    // Any one byte changed can fail in many ways, but never panics.
    for at in 0..whole.len() {
        for value in [0, 1, 0x11, 0x7f, 0xff] {
            let mut changed = whole.clone();
            changed[at] = value;
            if let Ok(content) = load(&sealed(&rom, &changed)) {
                let Content::Ready(image) = content else {
                    panic!("byte {at} as {value}");
                };
                assert_eq!(image.bytes(), rom);
            }
        }
    }
}

/// One block that holds members of these sizes, with these checksums.
fn solid(coder: &[u8], packed: &[u8], members: &[(u64, u32)]) -> Vec<u8> {
    let size = members.iter().map(|(size, _)| size).sum();
    let mut bytes = vec![id::HEADER, id::MAIN_STREAMS];
    bytes.extend(streams(0, coder, packed.len() as u64, size, None));
    let count = members.len() as u8;
    bytes.extend([id::SUBSTREAMS, id::UNPACK_COUNT, count, id::SIZE]);
    // The last size is what is left of the block.
    for (size, _) in &members[..members.len() - 1] {
        bytes.extend(number(*size));
    }
    bytes.extend([id::CRC, 1]);
    for (_, crc) in members {
        bytes.extend(crc.to_le_bytes());
    }
    bytes.extend([id::END, id::END, id::FILES, count, id::END, id::END]);
    sealed(packed, &bytes)
}

#[test]
fn files_after_the_game_in_its_block_are_checked_for_the_end_only() {
    let rom = game(1);
    let crc = crc32fast::hash(&rom);
    let data = [&rom[..], &[7; 5010]].concat();
    // One that could be a game by its size, and one that could not.
    let members = [(8192, crc), (5000, 0), (10, 0)];
    assert_eq!(ready_bytes(&solid(COPY, &data, &members)), rom);
    let data = &data[..data.len() - 10];
    assert_eq!(ready_bytes(&solid(COPY, data, &members[..2])), rom);
}

#[test]
fn skipped_data_counts_against_the_expansion_limit() {
    // A block that claims to hold this much before a game.
    let (packed, coder, _) = stream(SOLID, 0);
    let archive = |before| solid(&coder, &packed, &[(before, 0), (8192, 0)]);
    // Within the limit, only decoding shows that the data is not there.
    assert!(matches!(refused(&archive(1 << 20)), Error::Archive(_)));
    let most = EXPANSION_LIMIT;
    assert!(matches!(refused(&archive(most + 1)), Error::Limit(_)));
}

#[test]
fn unsupported_archives_say_so() {
    for bytes in [FILTERED_GAME, UNREADABLE_GAME, PASSWORD] {
        assert!(matches!(refused(bytes), Error::Unsupported(_)));
    }
    let other = sealed(&game(1), &header(&[3, 3, 4, 1], 8192, 8192, Some(0)));
    assert!(matches!(refused(&other), Error::Unsupported(_)));
    // The same block without a possible game is only an archive without one.
    let small = sealed(&[0; 9], &header(&[3, 3, 4, 1], 9, 9, Some(0)));
    assert!(matches!(refused(&small), Error::NoGame));
    assert!(matches!(refused(&sealed(&[], &[])), Error::NoGame));
}

#[test]
fn a_stop_during_decoding_is_no_damage() {
    let cancelled = AtomicBool::new(true);
    let expired = Control {
        cancel: &RUNNING,
        deadline: Instant::now(),
        boot_code: BootCode::Accepted,
    };
    let scratch = Scratch::new();
    for control in [expired, Control::new(&cancelled)] {
        let file = File::open(scratch.file("solid.7z", SOLID)).unwrap();
        let result = open(file, SOLID.len() as u64, control);
        assert!(matches!(result, Err(Error::Limit(_) | Error::Cancelled)));
    }

    // Stop when the input runs dry in the middle of a game. The decoder
    // reports only that something went wrong.
    let (packed, coder, _) = stream(SEPARATE, 1);
    let short = &packed[..packed.len() - 100];
    let archive = sealed(short, &header(&coder, short.len() as u64, 8192, None));
    let mut file = File::open(scratch.file("short", &archive)).unwrap();
    let cancel = AtomicBool::new(false);
    let control = Control::new(&cancel);
    let mut source = source(&mut file, archive.len() as u64, control);
    let block = read_header(&mut source).unwrap().pop().unwrap();
    let read = |data: &mut Decoder<'_, '_>| {
        let error = data.read_exact(&mut [0; 8192]).unwrap_err();
        decoded(error)
    };
    let mut data = Decoder::new(&block, &mut source).unwrap();
    assert!(matches!(read(&mut data), Error::Archive(_)));
    let mut data = Decoder::new(&block, &mut source).unwrap();
    cancel.store(true, Ordering::Relaxed);
    assert!(matches!(read(&mut data), Error::Cancelled));
}

#[test]
fn a_changed_boot_code_opens_only_to_play() {
    let mut bytes = game(0);
    // After the end of the IPL3's code.
    bytes[0xf80] ^= 1;
    let size = bytes.len() as u64;
    let header = header(COPY, size, size, Some(crc32fast::hash(&bytes)));
    let packed = sealed(&bytes, &header);
    assert!(matches!(refused(&packed), Error::NoGame));
    let scratch = Scratch::new();
    let opened = super::super::open_to_play(&scratch.file("hack.7z", &packed), &RUNNING);
    let Content::Ready(image) = opened.unwrap() else {
        panic!("expected one game");
    };
    assert_eq!(image.bytes(), bytes);
}
