#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the layout and controls of the CPU lifetime cartridges."""

import importlib.util
from pathlib import Path
from struct import unpack_from
import unittest

SPEC = importlib.util.spec_from_file_location("roms", Path(__file__).with_name("roms.py"))
roms = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(roms)


class LifetimeImages(unittest.TestCase):
    def test_overlay_changes_only_the_pi_source(self):
        image = bytearray(roms.image(roms.overlay()))
        control = roms.image(roms.overlay(same=True))
        # IPL3 places ROM 0x1000 at 0x400. BNE ends the first page.
        # DMA writes the slot and leaves the adjacent return intact.
        branch, slot, ret = unpack_from(">3I", image, 0x2BFC)
        self.assertEqual((branch, slot, ret), (0x16C0FFF5, 0x26B50001, 0x03E00008))
        self.assertEqual(unpack_from(">2I", image, 0x1400), (0x26B50002, ret))
        image[0x1400:0x1408] = image[0x2C00:0x2C08]
        self.assertEqual(image, control)

    def test_indirect_changes_only_two_destinations(self):
        image = bytearray(roms.image(roms.indirect()))
        control = roms.image(roms.indirect(same=True))
        table = unpack_from(">8I", image, 0x1400)
        a, b, c = 0x80001FD0, 0x80002FD0, 0x80003FD0
        self.assertEqual(table[::2], (a, b, a, c))
        self.assertEqual(table[1::2], (1 << 20, 1 << 19, 1 << 18, 1 << 18))
        for page, step in [(0x2000, 5), (0x3000, 9), (0x4000, -13)]:
            offset = 0x1000 + page - 0x400
            # ADDIU loads the signed weight twelve words before the slot.
            self.assertEqual(unpack_from(">I", image, offset - 12 * 4)[0],
                             0x240D0000 | (step & 0xFFFF))
            # Branch to the loop head, then add the call ordinal in its slot.
            self.assertEqual(unpack_from(">2I", image, offset - 4), (0x1580FFF8, 0x024B9021))
        for offset in (0x1408, 0x1418):
            image[offset:offset + 4] = image[0x1400:0x1404]
        self.assertEqual(image, control)
