// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{ExecutionExit, HostAccessError, Machine, PhysicalAddress, RunRequest, VirtualAddress};

const ENTRY: VirtualAddress = VirtualAddress(0xffff_ffff_8000_0400);
const DATA: PhysicalAddress = PhysicalAddress(0x2000);
const ADDRESS: VirtualAddress = VirtualAddress(0xffff_ffff_8000_2000);

fn run(machine: &mut Machine, instructions: u64) {
    let report = machine.run(RunRequest {
        instruction_budget: instructions,
        stop_at: None,
        event_at: None,
    });
    assert_eq!(report.exit, ExecutionExit::BudgetExhausted);
    assert_eq!(report.retired, instructions);
}

/// A machine whose cached KSEG0 store left 0x11111111 in a dirty data
/// line at `DATA`, over 0xaaaaaaaa in RDRAM, and that next loads the word
/// into t2.
fn dirty_line() -> Machine {
    let program: Vec<u8> = [
        0xad09_0000u32, // sw t1, 0(t0)
        0x8d0a_0000,    // lw t2, 0(t0)
        0,
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    let mut machine =
        Machine::load_kernel_test_program(PhysicalAddress(0x400), ENTRY, &program).unwrap();
    machine.cop0.as_mut().unwrap().config |= 1; // Cached KSEG0.
    machine.ram[DATA.0 as usize..][..4].copy_from_slice(&[0xaa; 4]);
    machine.cpu.gpr[8] = ADDRESS.0;
    machine.cpu.gpr[9] = 0x1111_1111;
    run(&mut machine, 1);
    let cache = machine.dcache.as_ref().unwrap();
    assert_eq!(cache.dirty_hit(ADDRESS, DATA), Some(DATA));
    machine
}

fn load(machine: &mut Machine, address: PhysicalAddress) -> [u8; 4] {
    let mut word = [0; 4];
    machine.load_for_host(address, &mut word).unwrap();
    word
}

#[test]
fn a_cached_host_store_reaches_the_dirty_line_the_program_reads() {
    let mut machine = dirty_line();
    // The host sees what the program would load, not the stale RDRAM.
    assert_eq!(load(&mut machine, DATA), [0x11; 4]);
    let digest = machine.state_digest();
    machine.store_for_host(DATA, &[0x22; 4], true).unwrap();
    assert_ne!(machine.state_digest(), digest);
    assert_eq!(&machine.ram[DATA.0 as usize..][..4], &[0xaa; 4]);
    assert_eq!(load(&mut machine, DATA), [0x22; 4]);
    run(&mut machine, 1);
    assert_eq!(machine.cpu.gpr[10], 0x2222_2222);
    // The line stays dirty, so a later writeback carries the store.
    let cache = machine.dcache.as_ref().unwrap();
    assert_eq!(cache.dirty_hit(ADDRESS, DATA), Some(DATA));
}

#[test]
fn an_uncached_host_store_leaves_a_held_line_alone() {
    let mut machine = dirty_line();
    machine.store_for_host(DATA, &[0x33, 0x33], false).unwrap();
    assert_eq!(
        &machine.ram[DATA.0 as usize..][..4],
        &[0x33, 0x33, 0xaa, 0xaa]
    );
    // The program still loads its line, as after an uncached store.
    assert_eq!(load(&mut machine, DATA), [0x11; 4]);
    run(&mut machine, 1);
    assert_eq!(machine.cpu.gpr[10], 0x1111_1111);
}

#[test]
fn a_host_store_without_a_line_writes_rdram() {
    let mut machine = dirty_line();
    let other = PhysicalAddress(0x3004);
    machine.store_for_host(other, &[0x44], true).unwrap();
    assert_eq!(machine.ram[0x3004], 0x44);
    assert_eq!(load(&mut machine, PhysicalAddress(0x3004)), [0x44, 0, 0, 0]);
    // No line was allocated for it.
    let cache = machine.dcache.as_ref().unwrap();
    assert!(
        cache
            .hit(
                VirtualAddress(0xffff_ffff_8000_3000),
                PhysicalAddress(0x3000)
            )
            .is_none()
    );
}

#[test]
fn a_host_store_reaches_a_line_at_the_aliased_index() {
    let mut machine = dirty_line();
    // A mapped page can place physical 0x2000 at the index of virtual
    // bit 12 set; tag it there as Index Store Tag would.
    let alias = VirtualAddress(0xffff_ffff_8000_3000);
    machine
        .dcache
        .as_mut()
        .unwrap()
        .write_indexed_tag(alias, DATA.0 >> 12, true);
    machine.store_for_host(DATA, &[0x55; 4], true).unwrap();
    let cache = machine.dcache.as_ref().unwrap();
    assert_eq!(cache.hit(ADDRESS, DATA).unwrap().read::<4>(DATA), [0x55; 4]);
    assert_eq!(cache.hit(alias, DATA).unwrap().read::<4>(DATA), [0x55; 4]);
    assert_eq!(&machine.ram[DATA.0 as usize..][..4], &[0xaa; 4]);
}

#[test]
fn host_accesses_need_alignment_and_installed_rdram() {
    let mut machine = dirty_line();
    let mut three = [0; 3];
    for (address, length, error) in [
        (0x2001, 2, HostAccessError::Unaligned),
        (0x2002, 4, HostAccessError::Unaligned),
        (0x2000, 3, HostAccessError::Unaligned),
        (0x2000, 0, HostAccessError::Unaligned),
        (0x0040_0000, 4, HostAccessError::OutsideRdram),
    ] {
        let bytes = vec![0; length];
        assert_eq!(
            machine.store_for_host(PhysicalAddress(address), &bytes, true),
            Err(error)
        );
    }
    assert_eq!(
        machine.load_for_host(DATA, &mut three),
        Err(HostAccessError::Unaligned)
    );
    assert_eq!(&machine.ram[DATA.0 as usize..][..4], &[0xaa; 4]);
}

/// Each word of `bytes`, read one at a time by `load_for_host`, or `None`
/// where it refuses.
fn loads(machine: &Machine, bytes: usize) -> Vec<Option<[u8; 4]>> {
    (0..bytes)
        .step_by(4)
        .map(|address| {
            let mut word = [0; 4];
            machine
                .load_for_host(PhysicalAddress(address as u32), &mut word)
                .ok()
                .map(|()| word)
        })
        .collect()
}

#[test]
fn a_whole_rdram_read_matches_word_reads_and_zeroes_the_rest() {
    let mut machine = dirty_line();
    // A second line, at the alias index, holds the same address with other
    // bytes; the line at the address's own index wins, as for one load.
    let alias = VirtualAddress(0xffff_ffff_8000_3000);
    let cache = machine.dcache.as_mut().unwrap();
    cache.write_indexed_tag(alias, DATA.0 >> 12, true);
    let installed = machine.ram.len();
    // Past installed RDRAM, up to the Expansion Pak's 8 MiB, reads as zero.
    let mut all = vec![0xee; 8 << 20];
    let digest = machine.state_digest();
    machine.read_rdram_for_host(&mut all);
    assert_eq!(machine.state_digest(), digest);
    assert_eq!(&all[DATA.0 as usize..][..4], &[0x11; 4]);
    let words = loads(&machine, all.len());
    for (index, (word, chunk)) in words.iter().zip(all.as_chunks::<4>().0).enumerate() {
        match word {
            Some(word) => assert_eq!(word, chunk, "word {index:#x}"),
            None => assert!(
                index * 4 >= installed && *chunk == [0; 4],
                "word {index:#x}"
            ),
        }
    }
    // A shorter buffer takes the start.
    let mut head = vec![0; 0x2004];
    machine.read_rdram_for_host(&mut head);
    assert_eq!(&head[..], &all[..0x2004]);
    // A line holding an address no RDRAM device answers stays out, as a
    // host load there is refused.
    let unanswered = PhysicalAddress(0x5000);
    assert!(unanswered.0 as usize >= installed);
    let cache = machine.dcache.as_mut().unwrap();
    cache.write_indexed_tag(
        VirtualAddress(0xffff_ffff_8000_0000 | u64::from(DATA.0)),
        5,
        true,
    );
    assert!(machine.load_for_host(unanswered, &mut [0; 4]).is_err());
    machine.read_rdram_for_host(&mut all);
    assert_eq!(&all[unanswered.0 as usize..][..16], &[0; 16]);
}
