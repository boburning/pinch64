// SPDX-License-Identifier: GPL-3.0-or-later

//! Instrument only the private copy. Anchor each operation once so a
//! changed live path requires reconciliation before a recording can build.

use super::replace_once;

pub(super) fn instrument(name: &str, mut text: String) -> String {
    let edits: &[(&str, &str)] = match name {
        "machine.rs" => &[
            (
                "pub struct Machine {",
                "pub struct Machine {\n    pub(crate) bus_log: Option<Box<crate::bus::Recorder>>,",
            ),
            ("fast_map: None,", "fast_map: None,\n            bus_log: None,"),
        ],
        "hidden_rdram.rs" => &[
            ("identity_view: bool,", "identity_view: bool,\n    pub(crate) bus_writes: Option<Vec<Range<usize>>>,"),
            ("identity_view: false,", "identity_view: false,\n            bus_writes: None,"),
            (
                "pub(crate) fn record(&mut self, range: Range<usize>) {",
                "pub(crate) fn record(&mut self, range: Range<usize>) {\n        self.bus_write(range.clone());",
            ),
        ],
        // DPC completion bypasses the renderer's own written-page record.
        // Follow the validated data loop only, never hidden bits or TMEM.
        "dp.rs" => &[(
            "self.ram[range].copy_from_slice(write.bytes);",
            "if let Some(h) = &mut self.hidden_rdram { h.bus_write(range.clone()); }
            self.ram[range].copy_from_slice(write.bytes);",
        )],
        "reference/fast.rs" => &[
            (
                "self.fast = Some(Box::new(FastState::new(self.cpu.time)));",
                "self.fast = Some(Box::new(FastState::new(self.cpu.time)));\n        self.begin_bus_segment();",
            ),
            ("if !self.can_burst() {", "self.flush_bus_writes();\n        if !self.can_burst() {"),
            (
                "return Some(ExecutionExit::WatchpointDelivered {",
                "self.bus_between_steps(crate::BusEvent::Watch);\n            return Some(ExecutionExit::WatchpointDelivered {",
            ),
            (
                "return Some(ExecutionExit::InterruptDelivered);",
                "self.bus_interrupt(requested);\n            return Some(ExecutionExit::InterruptDelivered);",
            ),
        ],
        "reference.rs" => &[
            // Capture the requested lanes once. A narrow read can use an
            // aligned device word internally or fall back to a RAM read.
            ("fn read_uncached_word(", "fn live_uncached_word("),
            ("fn read_data<const WIDTH: usize>(", "fn live_data<const WIDTH: usize>("),
            ("fn read_ram_bytes(", "fn live_ram_bytes("),
            (
                ".read_uncached_word(address, aligned, Access::Load)?",
                ".live_uncached_word(address, aligned, Access::Load)?",
            ),
            (
                "self.read_ram_bytes(address, mapped, &mut bytes)?;",
                "self.live_ram_bytes(address, mapped, &mut bytes)?;",
            ),
            // Store after address checks, before the device can change its
            // own mode. Only a completed step publishes staged operands.
            (
                "let mapped = self.data_address(address, 4, access)?;",
                "let mapped = self.data_address(address, 4, access)?;
        self.bus_scalar(address, mapped.physical, 4, u64::from(value));",
            ),
            (
                "let mapped = self.data_address(address, WIDTH, Access::Store)?;",
                "let mapped = self.data_address(address, WIDTH, Access::Store)?;
        self.bus_scalar(address, mapped.physical, WIDTH, value);",
            ),
            (
                "self.store_repeat_merge(address, physical, self.cpu.gpr[register], transfer)?;",
                "self.bus_store(physical, transfer.width, &self.cpu.gpr[register].to_be_bytes(), true);
            self.store_repeat_merge(address, physical, self.cpu.gpr[register], transfer)?;",
            ),
            (
                "self.store_unconditional(address, mapped, &bytes[lanes])?;",
                "self.bus_store(mapped.physical, lanes.len(), &bytes[lanes.clone()], false);
            self.store_unconditional(address, mapped, &bytes[lanes])?;",
            ),
            (
                "if linked {\n                    let cached = mapped.cached;",
                "if linked {\n                    let cached = mapped.cached;
                    self.bus_store(mapped.physical, width, &target.to_be_bytes()[8-width..], !cached && self.mi_repeat_active());",
            ),
            (
                "self.finish_uncached_store(range);",
                "self.bus_finish_store(range);",
            ),
            (
                "let affects_interrupts =",
                "self.bus_move(&transfer, gpr);\n        let affects_interrupts =",
            ),
            (
                "self.fast_mapping_changed();\n        self.cop0",
                "self.fast_mapping_changed();
        if matches!(operation, TlbOperation::WriteRandom) { self.bus_cop0(None); }
        self.cop0",
            ),
        ],
        _ => &[],
    };
    for &(anchor, replacement) in edits {
        text = replace_once(&text, anchor, replacement);
    }
    text
}
