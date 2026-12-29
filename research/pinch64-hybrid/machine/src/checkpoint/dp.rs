// SPDX-License-Identifier: GPL-3.0-or-later

impl Dpc {
    // An RSP submission comes last in its tick. A deferred publication
    // also leaves no CPU retirement to account for.
    pub(crate) fn cpu_tick_owed(&self) -> bool {
        matches!(
            self.stage,
            OutputStage::Pending { tail_owed: true } | OutputStage::Applied
        )
    }
}
