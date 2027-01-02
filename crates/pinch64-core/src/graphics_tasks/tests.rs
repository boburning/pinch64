// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::{PhysicalAddress, sp_dma::SpDma};
use std::sync::mpsc;

const SP_MEM_ADDR: u32 = 0x0;
const SP_DRAM_ADDR: u32 = 0x4;
const SP_RD_LEN: u32 = 0x8;

fn recorder() -> (Recorder, mpsc::Receiver<&'static str>) {
    let (sender, events) = mpsc::channel();
    let recorder = Recorder::new(Box::new(move |event| {
        let name = match event {
            GraphicsTaskEvent::Started(_) => "started",
            GraphicsTaskEvent::Ended { .. } => "ended",
            GraphicsTaskEvent::Abandoned => "abandoned",
        };
        sender.send(name).unwrap();
    }));
    (recorder, events)
}

fn rsp_with_task(kind: u32, flags: u32) -> Rsp {
    let mut rsp = Rsp::default();
    for (at, word) in [(TASK_TYPE, kind), (TASK_FLAGS, flags)] {
        let address = PhysicalAddress(0x0400_0000 + at as u32);
        assert!(rsp.write_local_word(address, word));
    }
    rsp
}

/// A game interrupts a long graphics task for its sound.
#[test]
fn a_task_that_gives_way_ends_only_after_it_has_gone_on() {
    let (mut recorder, events) = recorder();
    let ram = [0; 0x2000];
    let seen = || events.try_iter().collect::<Vec<_>>();

    recorder.started(&rsp_with_task(GRAPHICS, RESUMED), &ram, None);
    recorder.broke(0);
    assert!(seen().is_empty(), "its start is unknown");

    recorder.started(&rsp_with_task(GRAPHICS, 0), &ram, None);
    recorder.broke(YIELDED);
    recorder.started(&rsp_with_task(2, 0), &ram, None);
    recorder.broke(0);
    assert_eq!(seen(), ["started"]);
    recorder.started(&rsp_with_task(GRAPHICS, RESUMED), &ram, None);
    recorder.broke(0);
    assert_eq!(seen(), ["ended"]);

    // Not every microcode says that it gives way.
    recorder.started(&rsp_with_task(GRAPHICS, RESUMED), &ram, None);
    recorder.broke(0);
    recorder.restored();
    assert_eq!(seen(), ["ended"]);

    recorder.started(&rsp_with_task(GRAPHICS, 0), &ram, None);
    recorder.restored();
    recorder.restored();
    assert_eq!(seen(), ["started", "abandoned"]);
}

/// Expectations from the RDP command formats: the image's texel size and
/// width, and the tile's corners with two bits of fraction.
#[test]
fn loads_read_the_rows_between_their_corners() {
    let corners = |s: u32, t: u32| s << 12 | t;
    for (opcode, size, first, last, expected) in [
        (LOAD_BLOCK, 2, corners(0, 0), corners(1023, 0), 0..2048),
        (LOAD_BLOCK, 0, corners(8, 1), corners(15, 0), 36..40),
        (
            LOAD_TILE,
            2,
            corners(4 * 4, 4 * 2),
            corners(4 * 11, 4 * 5),
            2 * (2 * 64 + 4)..2 * (5 * 64 + 12),
        ),
        (LOAD_TILE, 3, 0, corners(4 * 3, 4), 0..4 * (64 + 4)),
        (LOAD_TLUT, 2, 0, corners(4 * 15, 0), 0..32),
    ] {
        let (mut recorder, _events) = recorder();
        recorder.start = Some(Arc::new(Vec::new()));
        let image = [size << 19 | 63, 0x8012_3450];
        recorder.command(SET_TEXTURE_IMAGE, &image);
        recorder.command(opcode, &[first, last]);
        let base = 0x12_3450;
        let expected = base + expected.start..base + expected.end + 8;
        assert_eq!(recorder.reads, [expected], "{opcode:x} {size}");
    }
}

fn ram_of_numbers() -> Vec<u8> {
    (0..0x1000u32).flat_map(u32::to_be_bytes).collect()
}

/// Two transfers, the second one queued: 3 rows of 16 bytes that skip 8, and
/// one row of 8 bytes into IMEM.
fn transfers() -> SpDma {
    let mut dma = SpDma::default();
    for (offset, value) in [
        (SP_MEM_ADDR, 0x100),
        (SP_DRAM_ADDR, 0x400),
        (SP_RD_LEN, 8 << 20 | 2 << 12 | 15),
        (SP_MEM_ADDR, 0x1000),
        (SP_DRAM_ADDR, 0x800),
        (SP_RD_LEN, 7),
    ] {
        assert!(dma.write(offset, value));
    }
    dma
}

#[test]
fn a_transfer_lands_with_its_last_row() {
    let (mut dma, mut memory) = (transfers(), SpLocalMemory::default());
    let mut ram = ram_of_numbers();
    let landing = dma.finish_to_landing(&mut memory, &mut ram).unwrap();
    assert_eq!(
        landing,
        Landing {
            dmem: 0x120,
            bytes: 16,
            address: 0x430,
        }
    );
    assert_eq!(memory.bytes()[0x120..0x130], ram[0x430..0x440]);
    assert_eq!(memory.bytes()[0x1000..0x1008], [0; 8], "still queued");
    assert_eq!(dma.finish_to_landing(&mut memory, &mut ram), None);
    assert_eq!(memory.bytes()[0x1000..0x1008], ram[0x800..0x808]);
    assert!(!dma.active());
}

/// The recorded machine's own transfers report the same, beat by beat or not.
#[test]
fn a_transfer_of_the_guest_reports_what_differs_from_the_start() {
    for by_beat in [false, true] {
        let (mut recorder, _events) = recorder();
        recorder.start = Some(Arc::new(vec![0; 0x4000]));
        recorder.running = true;
        let recorder = Arc::new(Mutex::new(recorder));
        let (mut dma, mut memory) = (transfers(), SpLocalMemory::default());
        memory.tasks = Tap(Arc::downgrade(&recorder));
        let mut ram = ram_of_numbers();
        let layout = crate::ri::RdramMap::Linear(ram.len());
        if by_beat {
            for now in 0..1000 {
                dma.advance(now, &mut memory, &mut ram, None, || layout);
            }
            assert!(!dma.active());
        } else {
            dma.finish(&mut memory, &mut ram, None, layout, |_, _| {});
        }
        assert_eq!(
            recorder.lock().unwrap().loaded,
            [RdramBytes {
                offset: 0x430,
                bytes: ram[0x430..0x440].to_vec(),
            }]
        );
    }
}
