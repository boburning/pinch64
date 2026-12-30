#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the opt-in CLI with an authored IPL3 cartridge and fresh builds."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]
ROM = runpy.run_path(str(ROOT / "tools/bench/roms.py"))


def guest():
    # Install a kernel that counts syscalls in s5 and resumes after them.
    # Leave the general vector outside the plan. Then run the existing
    # VI and arithmetic workload alongside a scalar and vector RSP task.
    handler = [
        0x401A7000,  # mfc0 k0, EPC
        0x275A0004,  # addiu k0, k0, 4
        0x409A7000,  # mtc0 k0, EPC
        0x26B50001,  # addiu s5, s5, 1
        0x42000018,  # eret
    ]
    words = [0x40806000, 0x3C08A000]  # clear Status and use the uncached vector
    for i, word in enumerate(handler):
        words += ROM["store"](8, 0x180 + 4 * i, word)
    words += [0x24150000] + [0x0000000C] * 4
    return words + ROM["rsp_compute"]()


def console():
    # Leave the controller's answer in s1, bytes 1 to 4 of the EEPROM's
    # first block in s2 and a word stored above 4 MiB in s3, forever.
    si = [0xFF010401, 0xFFFFFFFF, 0x00000002, 0x080400FF, 0xFFFFFFFF, 0xFFFFFFFE]
    si += [0] * 9 + [1]
    lui, ori, lw, sw, store = (ROM[k] for k in ("lui", "ori", "lw", "sw", "store"))
    wait = [lw(12, 0x18, 13), ROM["andi"](12, 12, 3), ROM["bne"](12, 0, -3), 0]
    code = ROM["program_vi"]() + [lui(15, 0xA050)] + store(15, 0, 0x5A5A1234) + [lw(19, 0, 15)]
    code += [lui(13, 0xA480), lui(14, 0xA010), lui(11, 0x0010), lui(10, 0x1FC0), ori(10, 10, 0x7C0)]
    top = len(code)
    for i, word in enumerate(si):
        code += store(14, 4 * i, word)
    code += [sw(11, 0, 13), sw(10, 0x10, 13)] + wait  # write PIF RAM
    code += [sw(11, 0, 13), sw(10, 0x04, 13)] + wait  # read it back
    code += [lw(17, 4, 14), lw(18, 16, 14)]
    return code + ROM["branch_back"](code, top)


class CartridgeRun(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.cart = self.root / "guest.z64"
        self.plan = self.root / "cpu plan"
        self.record = self.root / "first run"
        self.bus = self.record / "bus.log"
        self.identity = self.record / "identity.json"
        words = guest()
        self.cart.write_bytes(ROM["image"](words))
        # The compatibility IPL3 loads its payload at 0x80000400.
        self.plan.write_text("80000400 " + ",".join(f"{w:08x}" for w in words) + "\n")

    def invoke(self, *args, status=0):
        result = subprocess.run([BINARY, "cartridge", *args], capture_output=True,
                                check=False, text=True, timeout=60)
        self.assertEqual(result.returncode, status, result.stderr[-1000:])
        if status:
            self.assertFalse(result.stdout)
            return result.stderr
        return json.loads(result.stdout)

    def test_kernel_fields_recording_and_replay(self):
        args = ("run", "--fields", "2", self.cart)
        control = self.invoke(*args, "--record", self.record)
        other = self.root / "second run"
        built = self.invoke(*args, "--record", other, "--plan", self.plan)
        report = control["report"]
        self.assertEqual(built["report"], report)
        self.assertEqual(report["rom_sha256"], hashlib.sha256(self.cart.read_bytes()).hexdigest())
        self.assertRegex(report["state_digest"], "^[a-f0-9]{64}$")
        self.assertEqual(report["timing"], {
            "name": "fast", "version": 4,
            "costs": {"slice_ticks": 3072, "burst_instruction_ticks": 1,
                      "line_fill_ticks": 44, "rsp_half_ticks": 3}})
        self.assertEqual(report["drawing_percent"], 100)
        self.assertGreater(report["rsp"]["compiled"], 0)
        self.assertEqual(report["cpu"]["gpr"][21], 4)
        self.assertGreater(report["cpu"]["gpr"][11], 0)  # completed compute laps
        first, last = report["fields"]
        self.assertLess(report["takeover_ticks"], first["event_tick"])
        self.assertLess(first["event_tick"], last["event_tick"])
        self.assertLess(first["at"]["retired"], last["at"]["retired"])
        self.assertEqual(last["ticks"], report["cpu"]["time"])
        self.assertEqual(last["at"]["faults"], 4)
        retired = last["at"]["retired"]
        self.assertGreaterEqual(retired, 11 * report["cpu"]["gpr"][11] - 2)
        self.assertEqual(control["share"]["compiled"], 0)
        self.assertGreater(built["share"]["compiled"], retired // 2)
        for run in (control, built):
            self.assertGreater(run["thread_cpu_ns"], 0)
            share = run["share"]
            self.assertEqual(sum(share[k] for k in (
                "compiled", "interpreted", "stepped_inside", "stepped_outside")), retired)
            self.assertLessEqual(share["by_word"], share["compiled"])

        for path in self.bus, self.identity:
            self.assertTrue(path.read_bytes() == (other / path.name).read_bytes())
            self.assertEqual(path.stat().st_mode & 0o077, 0)
        self.assertEqual(self.record.stat().st_mode & 0o077, 0)
        receipt = json.loads(self.identity.read_bytes())
        self.assertEqual(receipt["at"], last["at"])
        self.assertEqual(receipt["contract"], {k: report[k] for k in ("timing", "drawing_percent")})
        self.assertEqual((receipt["starts"], receipt["checkpoints"]), (1, 2))
        args = ("bus-replay", "--identity", self.identity, self.bus)
        plain = self.invoke(*args)
        generated = self.invoke(*args, "--plan", self.plan)
        # An old plan with the right entry PC but a different first word
        # must leave the whole function, including interior entries, to fallback.
        self.plan.write_text(self.plan.read_text().replace("40806000", "40806001", 1))
        self.assertEqual(self.invoke(*args, "--plan", self.plan), plain)
        self.assertEqual(plain["compiled"], 0)
        self.assertGreater(generated["compiled"], generated["interpreted"])
        for result in plain, generated:
            self.assertEqual(result["execution"], "untimed")
            self.assertEqual(result["recording"], receipt)
            self.assertEqual((result["faults"], result["checkpoints"]), (4, 2))
            self.assertEqual(sum(result[k] for k in ("compiled", "interpreted", "stepped")),
                             retired)

    def test_refuse_a_receipt_with_other_recording_timing_before_compiling(self):
        self.invoke("run", "--fields", "1", self.cart, "--record", self.record)
        receipt = json.loads(self.identity.read_bytes())
        contract = receipt["contract"]
        fast = contract["timing"]
        costs = fast["costs"]
        self.plan.write_text("not a plan")
        args = ("bus-replay", "--identity", self.identity, "--plan", self.plan, self.bus)
        def refuse(data):
            self.identity.write_text(data)
            error = self.invoke(*args, status=1)
            self.assertIn("recording timing", error)
            self.assertNotIn(str(self.root), error)
        # The positional forms carry the right values but lose field names.
        refuse(json.dumps(list(receipt.values())))
        refuse(json.dumps(receipt | {"contract": [fast, 100]}))
        refuse(json.dumps(receipt | {"contract": contract | {"timing": ["fast", 4, costs]}}))
        refuse(json.dumps(receipt | {"at": list(receipt["at"].values())}))
        refuse(json.dumps(receipt | {"at": receipt["at"] | {"other": 1}}))
        refuse(json.dumps(receipt) + " " * 4096)
        refuse(json.dumps({k: v for k, v in receipt.items() if k != "contract"}))
        refuse(json.dumps(receipt | {"contract": contract | {"drawing_percent": 50}}))
        for other in (
            {"name": "exact", "version": 1, "costs": {}},
            fast | {"name": "unknown"}, fast | {"version": fast["version"] + 1},
            fast | {"version": True},
            fast | {"costs": costs | {"line_fill_ticks": 0}},
            fast | {"costs": {k: v for k, v in costs.items() if k != "slice_ticks"}},
            fast | {"costs": costs | {"another_override": 1}},
        ):
            refuse(json.dumps(receipt | {"contract": contract | {"timing": other}}))
        # An ordinary dictionary would keep only the last, correct value.
        for key in ("line_fill_ticks", "version", "drawing_percent"):
            marker = f'"{key}":'
            data = json.dumps(receipt)
            self.assertEqual(data.count(marker), 1)
            refuse(data.replace(marker, marker + "0, " + marker))

    def test_wrong_receipt_and_truncated_log(self):
        self.invoke("run", "--fields", "1", self.cart, "--record", self.record)
        args = ("bus-replay", "--identity", self.identity, self.bus)
        original = self.identity.read_bytes()
        receipt = json.loads(original)
        receipt["sha256"][0] ^= 1
        self.identity.write_text(json.dumps(receipt))
        self.invoke(*args, "--plan", self.plan, status=1)
        self.identity.write_text(json.dumps(json.loads(original), sort_keys=True, indent=2))
        self.assertEqual(self.invoke(*args)["recording"], json.loads(original))
        self.identity.write_bytes(original)
        os.truncate(self.bus, self.bus.stat().st_size - 1)
        self.invoke(*args, status=1)
        self.invoke("bus-replay", self.bus, status=2)

    def test_refuse_bad_requests_and_preserve_existing_files(self):
        self.invoke("run", "--fields", "0", self.cart, status=2)
        args = ("run", "--fields", "1", "--record", self.record, self.cart)
        self.plan.write_text("not a plan")
        self.invoke(*args, "--plan", self.plan, status=1)
        self.assertFalse(self.record.exists())
        self.record.mkdir()
        self.bus.write_bytes(b"previous run")
        self.invoke(*args, status=1)
        self.assertEqual(self.bus.read_bytes(), b"previous run")
        self.assertFalse(self.identity.exists())
        link = self.root / "alias"
        link.symlink_to(self.record)
        self.invoke("run", "--fields", "1", "--record", link, self.cart, status=1)
        self.assertTrue(link.is_symlink())
        self.assertEqual(self.bus.read_bytes(), b"previous run")

    def test_an_idle_wait_and_a_stalled_exception_are_distinct(self):
        # Branching to itself with video off spends time without retiring
        # every lap. Only the actual CPU work should reach the receipt.
        self.cart.write_bytes(ROM["image"]([0x1000FFFF, 0] * 8))
        run = self.invoke("run", "--fields", "1", "--record", self.record, self.cart)
        stop, = run["report"]["fields"]
        self.assertIsNone(stop["event_tick"])
        self.assertGreater(stop["ticks"], run["report"]["takeover_ticks"])
        replay = self.invoke("bus-replay", "--identity", self.identity, self.bus)
        self.assertEqual(replay["interpreted"] + replay["stepped"], stop["at"]["retired"])
        self.assertLess(stop["at"]["retired"], stop["ticks"] - run["report"]["takeover_ticks"])

        # A reserved function at the vector delivers again forever without
        # changing the machine or advancing guest time.
        words = [0x40806000, 0x3C08A000] + ROM["store"](8, 0x180, 5) + [5] + [0] * 16
        self.cart.write_bytes(ROM["image"](words))
        failed = self.root / "stalled"
        reason = self.invoke("run", "--fields", "1", "--record", failed, self.cart, status=1)
        self.assertTrue(reason.startswith("cartridge stalled at "), reason)
        self.assertFalse((failed / "identity.json").exists())

    def test_a_drawing_guest_needs_discarded_draws(self):
        # Fill eight RGBA16 pixels. Then keep the word that was there before
        # in s0, so the report shows whether anything was drawn.
        commands = [0x3F100003, 0x00200000, 0x3E000000, 0x00210000, 0x2D000000, 0x00010008,
                    0x2F300000, 0, 0x37000000, 0x43215678, 0x3600C004, 0, 0x29000000, 0]
        words = [ROM["lui"](15, 0xA020)] + ROM["store"](15, 0, 0x12341235)
        words += [ROM["lui"](14, 0xA010)]
        for i, word in enumerate(commands):
            words += ROM["store"](14, 4 * i, word)
        words += [ROM["lui"](13, 0xA410)] + ROM["store"](13, 0, 0x100000)
        words += ROM["store"](13, 4, 0x100000 + 4 * len(commands))
        # Wait until the pipe has taken the list (DPC_STATUS.DMA_BUSY).
        words += [ROM["lw"](12, 0x0C, 13), ROM["andi"](12, 12, 0x100),
                  ROM["bne"](12, 0, -3), 0, ROM["lw"](16, 0, 15)]
        words += guest()
        self.cart.write_bytes(ROM["image"](words))
        self.plan.write_text("80000400 " + ",".join(f"{w:08x}" for w in words) + "\n")
        args = ("run", "--fields", "2", self.cart)
        reason = self.invoke(*args, status=1)
        self.assertIn("UnsupportedAddress", reason)  # the store to DPC_END
        args = (*args, "--discard-draws")
        control = self.invoke(*args, "--record", self.record)
        report = control["report"]
        self.assertIs(report["draws_discarded"], True)
        self.assertEqual(report["cpu"]["gpr"][16], 0x12341235)
        self.assertEqual(report["cpu"]["gpr"][21], 4)
        built = self.invoke(*args, "--plan", self.plan)
        self.assertEqual(built["report"], report)
        self.assertGreater(built["share"]["compiled"], 0)
        replay = self.invoke("bus-replay", "--identity", self.identity, self.bus)
        self.assertEqual(replay["interpreted"] + replay["stepped"],
                         report["fields"][-1]["at"]["retired"])

    def test_draws_submitted_by_the_rsp_are_discarded(self):
        scene = (ROOT / "crates/pinch64-headless/tests/fixtures/libdragon-rdp-scene"
                 / "rdpscene.z64")
        args = ("run", "--fields", "4", scene)
        self.assertIn("RspUnsupportedInstruction", self.invoke(*args, status=1))
        args = (*args, "--discard-draws")
        report = self.invoke(*args, "--record", self.record)["report"]
        self.assertEqual(self.invoke(*args)["report"], report)
        replay = self.invoke("bus-replay", "--identity", self.identity, self.bus)
        self.assertEqual(replay["checkpoints"], 4)
        self.assertEqual(replay["interpreted"] + replay["stepped"],
                         report["fields"][-1]["at"]["retired"])

    def test_the_run_holds_the_input_and_boots_with_the_save_and_memory(self):
        words = console()
        cart = bytearray(ROM["image"](words))
        cart[0x3C:0x40] = b"ED\0\x10"  # homebrew header: 4 Kbit EEPROM
        self.cart.write_bytes(cart)
        self.plan.write_text("80000400 " + ",".join(f"{w:08x}" for w in words) + "\n")
        save, script = self.root / "save", self.root / "script"
        save.write_bytes(bytes(range(1, 9)) + bytes(504))
        script.write_text("0 0x0 0 0\n12 0x8000 5 -3\n")
        extra = ("--input", script, "--save", save, "--expansion-pak")
        def run(fields, *args):
            report = self.invoke("run", "--fields", str(fields), *args, self.cart)["report"]
            return report, [w & 0xFFFFFFFF for w in report["cpu"]["gpr"][17:20]]

        report, bare = run(2)
        self.assertNotIn("launch", report)
        self.assertEqual(bare[0], 0)  # controller 1, neutral
        self.assertNotEqual(bare[2], 0x5A5A1234)
        self.assertEqual(run(2, *extra)[1], [0, 0x02030405, 0x5A5A1234])
        report, held = run(20, *extra, "--record", self.record)
        self.assertEqual(held, [0x800005FD, 0x02030405, 0x5A5A1234])
        self.assertEqual(report["launch"], {
            "save_sha256": hashlib.sha256(save.read_bytes()).hexdigest(),
            "input_sha256": hashlib.sha256(script.read_bytes()).hexdigest(),
            "expansion_pak": True})
        self.assertEqual(run(20, *extra, "--plan", self.plan)[0], report)
        replay = self.invoke("bus-replay", "--identity", self.identity, self.bus)
        self.assertEqual(replay["checkpoints"], 20)

        # The guest reads the state of request 12 during the thirteenth.
        self.assertEqual(run(12, *extra)[1][0], 0)
        self.assertEqual(run(13, *extra)[1][0], 0x800005FD)

        refuse = ("run", "--fields", "20", *extra, self.cart)
        for text, reason in (("0 0x0 0 0\nend 5\n", "ends before the run"),
                             (f"program {'0' * 64}\n", "is for program"),
                             ("start boot\n", "this run"),
                             ("0 0x0\n", "line 1")):
            script.write_text(text)
            self.assertIn(reason, self.invoke(*refuse, status=1))
        cart[0x3F] |= 1  # with a clock
        self.cart.write_bytes(cart)
        script.write_text("start boot\n")
        self.assertIn("clock", self.invoke(*refuse, status=1))
        save.write_bytes(bytes(511))
        self.assertIn("save", self.invoke("run", "--fields", "2", "--save", save, self.cart,
                                          status=1).lower())

    def test_stop_during_live_execution_gives_no_receipt(self):
        self.cart.write_bytes(ROM["image"]([0xBD120000] + [0] * 15))
        self.invoke("run", "--fields", "1", self.cart, "--record", self.record, status=1)
        self.assertTrue(self.bus.is_file())
        self.assertFalse(self.identity.exists())


if __name__ == "__main__":
    BINARY = Path(sys.argv.pop(1)).resolve()
    unittest.main()
