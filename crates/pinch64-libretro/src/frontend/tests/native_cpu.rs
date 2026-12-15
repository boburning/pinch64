// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use pinch64_core::{NativeCpuStats, PhysicalAddress};

fn inspect<T>(read: impl FnOnce(&Cartridge) -> T) -> T {
    let state = frontend();
    let Some(Content::Cartridge(cart)) = &state.content else {
        panic!("expected a loaded cartridge");
    };
    read(cart)
}

fn stats() -> NativeCpuStats {
    inspect(|cart| cart.cpu.stats())
}

fn digest() -> [u8; 32] {
    inspect(|cart| cart.session.machine().state_digest())
}

fn iterations() -> u64 {
    let cpu = inspect(|cart| cart.session.machine().observe_cpu());
    let count = cpu.register(12).unwrap();
    // Each load reads the preceding store. The loaded value advances
    // before the independent counter, so it may be one iteration ahead.
    assert!((count..=count + 1).contains(&cpu.register(9).unwrap()));
    count
}

fn image() -> Vec<u8> {
    let mut image =
        include_bytes!("../../../../pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64")
            .to_vec();
    let code = [
        // Write back 500 increments for an independent physical memory check.
        0x3c08_8030u32, // lui t0, 0x8030
        0x2409_01f4,    // addiu t1, zero, 500
        0xad00_0000,    // sw zero, 0(t0)
        0x8d0a_0000,    // count: lw t2, 0(t0)
        0x254a_0001,    // addiu t2, t2, 1
        0xad0a_0000,    // sw t2, 0(t0)
        0x2529_ffff,    // addiu t1, t1, -1
        0x1520_fffb,    // bne t1, zero, count
        0,
        0xbd15_0000, // cache hit writeback invalidate
        // Keep a reusable indexed block hot on the next cache line.
        0x2508_0010, // addiu t0, t0, 16
        0xad00_0000, // sw zero, 0(t0)
        0x0100_5821, // addu t3, t0, zero
        0x240c_0000, // addiu t4, zero, 0
        0x8d69_0000, // loop: lw t1, 0(t3)
        0x2529_0001, // addiu t1, t1, 1
        0x312a_000c, // andi t2, t1, 12
        0x010a_5821, // addu t3, t0, t2
        0xad69_0000, // sw t1, 0(t3)
        0x258c_0001, // addiu t4, t4, 1
        0x1000_fff9, // b loop
        0,
    ];
    image[0x10..0x14].copy_from_slice(&(4 * code.len() as u32).to_be_bytes());
    image.extend(code.into_iter().flat_map(u32::to_be_bytes));
    image
}

// Same hardware and ports, with a separate reference CPU session. A
// frontend without options gets a card on port 1. Attaching a renderer
// enables hidden RDRAM, which also contributes to the digest.
fn reference(image: &[u8]) -> [[u8; 32]; 2] {
    let hardware = inspect(|cart| cart.session.hardware());
    let mut session =
        CartridgeSession::boot_with_controller_pak(image.to_vec(), None, hardware, fresh_card(0))
            .unwrap();
    #[cfg(feature = "rdp")]
    if let Some(device) = inspect(|cart| cart.initial_renderer.as_ref().map(|r| r.device().clone()))
    {
        let renderer = host::Renderer::on_device(device, hardware.expansion_pak).unwrap();
        assert!(session.attach_renderer(renderer));
    }
    std::array::from_fn(|_| {
        // The program deliberately leaves VI blank.
        let ports = [Some(Default::default()); PORTS];
        assert_eq!(session.run_field_with_ports(ports), CartridgeField::NoField);
        session.machine().state_digest()
    })
}

#[test]
fn native_cartridge_progress_follows_the_loaded_timeline() {
    let _instance = INSTANCE.lock().unwrap_or_else(|e| e.into_inner());
    let image = image();
    let game = sys::retro_game_info {
        path: core::ptr::null(),
        data: image.as_ptr().cast(),
        size: image.len(),
        meta: core::ptr::null(),
    };
    // SAFETY: one test frontend, valid image and live state buffers of
    // the indicated lengths. Inspect the engine only between calls.
    unsafe {
        retro_set_environment(Some(plain_environment));
        retro_init();
        assert!(retro_load_game(&raw const game));
        let [first, next] = reference(&image);
        assert_ne!(first, next);
        let mut state = vec![0; retro_serialize_size()];
        retro_run();
        let word = inspect(|cart| {
            cart.session
                .machine()
                .observe_word(PhysicalAddress(0x30_0000))
        });
        assert_eq!(word, Some(500));
        assert_eq!(digest(), first);
        let completed = iterations();
        assert!(completed > 0);
        let initial = stats();
        assert!(initial.retired > 0 && initial.reference_retired > 0);
        assert!(retro_serialize(state.as_mut_ptr().cast(), state.len()));
        retro_run();
        assert_eq!(digest(), next);
        // The entire second request runs the eight-word loop.
        let expected = completed + host::CARTRIDGE_FIELD_BUDGET / 8;
        assert_eq!(iterations(), expected);
        let continued = stats();
        assert!(continued.retired > initial.retired);

        assert!(!retro_unserialize(state.as_ptr().cast(), 1));
        assert_eq!(stats().retired, continued.retired);
        assert_eq!(digest(), next);
        assert!(retro_unserialize(state.as_ptr().cast(), state.len()));
        assert_eq!(stats().entries, 0);
        assert_eq!(stats().reused_retired, 0);
        assert_eq!(digest(), first);
        assert_eq!(iterations(), completed);
        retro_run();
        assert_eq!(digest(), next);
        assert_eq!(iterations(), expected);
        let resumed = stats();
        assert!(resumed.reused_blocks > 0);
        assert!(resumed.reused_retired > 0 && resumed.reused_retired <= resumed.retired);

        retro_reset();
        assert_eq!(stats().entries, 0);
        retro_run();
        assert_eq!(digest(), first);
        assert_eq!(iterations(), completed);
        assert!(stats().reused_retired > 0);
        retro_unload_game();
        assert!(retro_load_game(&raw const game));
        assert_eq!(stats().entries, 0);
        retro_run();
        assert_eq!(digest(), first);
        assert_eq!(stats().reused_retired, 0);
        retro_unload_game();
        retro_deinit();
    }
}
