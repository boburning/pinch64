// SPDX-License-Identifier: GPL-3.0-or-later

//! The clocks that each CACHE operation takes beyond its own tick, by the line
//! that it finds. The tests of the research runtime's C code read this file
//! too, so that both runtimes of the profile charge the same.

/// Data cache operations. The line at the index is none, the one named, or
/// another. Then the last two again, changed by a store.
pub(crate) const DATA: [(u32, [u32; 5]); 6] = [
    (0x01, [4, 6, 6, 17, 17]), // Index Writeback Invalidate
    (0x09, [5, 5, 5, 5, 5]),   // Index Store Tag
    (0x0d, [6, 6, 6, 4, 10]),  // Create Dirty Exclusive
    (0x11, [4, 6, 4, 6, 4]),   // Hit Invalidate
    (0x15, [4, 6, 4, 10, 4]),  // Hit Writeback Invalidate
    (0x19, [4, 4, 4, 17, 4]),  // Hit Writeback
];

/// Instruction cache operations, on none, the line named or another.
pub(crate) const CODE: [(u32, [u32; 3]); 5] = [
    (0x00, [5, 5, 5]), // Index Invalidate
    (0x08, [6, 6, 6]), // Index Store Tag
    (0x10, [5, 7, 5]), // Hit Invalidate
    (0x14, [0, 0, 0]), // Fill, which the next fetch pays for
    (0x18, [5, 5, 5]), // Hit Writeback
];
