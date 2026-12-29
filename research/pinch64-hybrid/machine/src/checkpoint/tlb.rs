// SPDX-License-Identifier: GPL-3.0-or-later

impl Tlb {
    pub(crate) fn checkpoint_values(&self, add: &mut impl FnMut(&str, u64)) {
        let Self {
            index,
            random,
            wired,
            pending_wired,
            current_wired_write,
            staging,
            entries,
            recent: _,
        } = self;
        add("Index", (*index).into());
        add("Random", (*random).into());
        add("Wired", (*wired).into());
        if let Some(value) = pending_wired {
            add("Wired pending", (*value).into());
        }
        if let Some(value) = current_wired_write {
            add("Wired written", (*value).into());
        }

        let mut entry = |name: &str, Entry { hi, lo, page_mask }: Entry| {
            add(&format!("{name} hi"), hi);
            add(&format!("{name} lo0"), lo[0].into());
            add(&format!("{name} lo1"), lo[1].into());
            add(&format!("{name} mask"), page_mask.into());
        };
        entry("staged entry", *staging);
        for (index, &installed) in entries.iter().enumerate() {
            if let Some(held) = installed {
                entry(&format!("entry {index}"), held);
            }
        }
    }
}
