# SPDX-License-Identifier: GPL-3.0-or-later
"""Four-port capability negotiation, field observations and supervision.

A stand-in desktop follows the startup and control protocol in
crates/pinch64-desktop/README.md ("Agent control") up to a chosen point
and then hangs. The runner's host deadline must end the run as timed_out,
keep the evidence it gathered, and kill and reap only its own child.
"""

import argparse
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from unittest.mock import Mock, patch

import four_ports


class FieldEvidence(unittest.TestCase):
    def setUp(self):
        self.hello = {
            "protocol": 1, "session": "s", "timeline": 0, "field": 0,
            "engine": "reference", "renderer": None, "cartridge": "probe",
            "controller_polls": True, "quit_completion": True,
        }

    def report(self):
        return {"rom_sha256": "probe", "expected": [four_ports.PRESSED, four_ports.NEUTRAL],
                "fields": [], "mismatches": []}

    def test_missing_capability_stops_before_input(self):
        for capability in ("controller_polls", "quit_completion", "save_digests"):
            save = Path("unused.sav") if capability == "save_digests" else None
            for absent in (True, False):
                with self.subTest(capability=capability, absent=absent):
                    hello = self.hello.copy()
                    if absent:
                        hello.pop(capability, None)
                    else:
                        hello[capability] = False
                    peer = Mock(spec=four_ports.Session, hello=hello)
                    with self.assertRaises(four_ports.Incomplete) as caught:
                        four_ports.exercise(peer, self.report(), save)
                    self.assertEqual(caught.exception.outcome, "unsupported")
                    peer.attach.assert_not_called()
                    peer.set.assert_not_called()
                    peer.step.assert_not_called()

    def input_peer(self, final_poll_field):
        # Four pads press A, Start, B and D-up, then release together.
        steps, observations = [], []
        for index, high in enumerate(((128, 16, 64, 8), (0, 0, 0, 0))):
            polls = [{"guest_ticks": 10 * index + 5, "bytes": [b, 0, 0, 0]} for b in high]
            pads = {f"p{i}": {"port": i, "sdl": {"buttons": [] if index else [button]}}
                    for i, button in enumerate(("south", "start", "west", "dpad_up"), 1)}
            ports = [{"buttons": f"0x{b:02x}00", "x": 0, "y": 0} for b in high]
            steps.append({
                "stop": "fields", "ran": 1, "next_field": index + 1,
                "fields": [{"field": index, "timeline": 0, "outcome": "field", "halt": None,
                            "pads": pads, "ports": ports, "polls": polls}],
            })
            observations.append({
                "session": "s", "timeline": 0, "field": index + 1, "guest_ticks": 10 * (index + 1),
                "last_polls": {"field": index, "ports": polls},
            })
        observations[-1]["last_polls"]["field"] = final_poll_field

        def observe(op, **fields):
            self.assertEqual(op, "observe")
            self.assertFalse(fields.get("save_digests"))
            return observations.pop(0)

        peer = Mock(spec=four_ports.Session, hello=self.hello)
        peer.attach.side_effect = lambda pad, port: port
        peer.step.side_effect = steps
        peer.call.side_effect = observe
        return peer

    def test_input_without_save_digests_requires_current_polls(self):
        report = self.report()
        four_ports.exercise(self.input_peer(final_poll_field=1), report, None)
        self.assertEqual(report["mismatches"], [])
        self.assertEqual(len(report["fields"]), 2)

        # The release bytes and clock still match. Only the field is stale.
        with self.assertRaises(four_ports.ControlError):
            four_ports.exercise(self.input_peer(final_poll_field=0), self.report(), None)


STAND_IN = textwrap.dedent("""\
    import json, os, socket, sys, time
    hang = sys.argv[-1]
    endpoint = sys.argv[sys.argv.index("--control") + 1]
    with open(os.path.join(os.path.dirname(endpoint), "stand-in.pid"), "w") as file:
        file.write(str(os.getpid()))
    if hang == "startup":
        time.sleep(25)
    listener = socket.create_server(("127.0.0.1", 0))
    with open(endpoint, "w") as file:
        json.dump({"address": "127.0.0.1:%d" % listener.getsockname()[1],
                   "token": "t", "pid": os.getpid(), "protocol": 1}, file)
    print(json.dumps({"format": "pinch64-desktop-startup", "version": 1,
                      "outcome": "ready", "stage": "control",
                      "requests_attempted": 0}), flush=True)
    connection, _ = listener.accept()
    reader = connection.makefile("r")
    hello = json.loads(reader.readline())
    connection.sendall((json.dumps({
        "ok": True, "id": hello["id"], "protocol": 1, "session": "s",
        "timeline": 0, "field": 0, "engine": "reference", "renderer": None,
        "cartridge": hang, "controller_polls": True,
        "quit_completion": True}) + "\\n").encode())
    attach = json.loads(reader.readline())
    if hang == "wrong-id":
        # An unmatched reply leaves the request pending before any deadline.
        connection.sendall((json.dumps({"ok": True, "id": attach["id"] + 1, "port": 1})
                            + "\\n").encode())
    time.sleep(25)
    """)


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


@unittest.skipUnless(os.name == "posix", "the stand-in uses a POSIX shebang")
class FrozenDesktop(unittest.TestCase):
    def run_until_frozen(self, hang):
        with tempfile.TemporaryDirectory(prefix="pinch64-test-") as directory:
            directory = Path(directory)
            desktop = directory / "desktop"
            desktop.write_text(f"#!{sys.executable}\n" + STAND_IN)
            desktop.chmod(0o700)
            # The runner passes the cartridge last. The stand-in reads where
            # to hang from it and reports it as the hello's cartridge.
            report = {"expected": four_ports.NEUTRAL, "rom_sha256": hang,
                      "fields": [], "mismatches": [], "last_ack": None,
                      "quit_completed": False}
            args = argparse.Namespace(timeout=2.0)
            # Another process the runner does not own must survive.
            bystander = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])
            self.addCleanup(bystander.wait)
            self.addCleanup(bystander.kill)
            started = time.monotonic()
            # The process timer and the session's socket deadline end at about
            # the same time and either can fire first; main() reports both as
            # timed_out. A refused exchange stops before either.
            expected = (four_ports.ControlError if hang == "wrong-id"
                        else (four_ports.Incomplete, TimeoutError))
            with self.assertRaises(expected) as caught:
                four_ports.launch(args, report, directory, desktop, hang, None)
            elapsed = time.monotonic() - started
            pid = int((directory / "stand-in.pid").read_text())
            if isinstance(caught.exception, four_ports.Incomplete):
                self.assertEqual(caught.exception.outcome, "timed_out")
            # A stand-in left running would sleep 25 s and exit 0.
            self.assertLess(elapsed, 20)
            self.assertEqual(report["exit"], -signal.SIGKILL)
            # Reaped, not merely signalled: the pid no longer names a process.
            self.assertFalse(alive(pid))
            self.assertIsNone(bystander.poll())
            return report

    def test_a_desktop_frozen_before_startup_times_out(self):
        report = self.run_until_frozen("startup")
        self.assertNotIn("startup", report)
        self.assertIsNone(report["last_ack"])

    def test_a_desktop_frozen_mid_session_keeps_its_evidence(self):
        report = self.run_until_frozen("session")
        self.assertEqual(report["startup"]["outcome"], "ready")
        self.assertEqual(report["hello"]["session"], "s")
        # Attaching port 1 was sent but never answered.
        self.assertEqual(report["last_ack"], "hello")
        self.assertFalse(report["quit_completed"])

    def test_a_refused_exchange_kills_and_reaps_before_the_deadline(self):
        # Only the runner's cleanup can end this stand-in within the timeout.
        report = self.run_until_frozen("wrong-id")
        self.assertEqual(report["last_ack"], "hello")


class SourceIdentity(unittest.TestCase):
    # Commands run from a Git hook inherit variables naming the outer repository.
    @patch.dict(os.environ, {k: v for k, v in os.environ.items() if not k.startswith("GIT_")},
                clear=True)
    def test_names_the_commit_and_tracked_changes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            git = ["git", "-C", directory, "-c", "user.name=t", "-c", "user.email=t@t",
                   "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"]
            subprocess.run([*git, "init", "-q"], check=True)
            (root / "tracked").write_text("a")
            subprocess.run([*git, "add", "tracked"], check=True)
            subprocess.run([*git, "commit", "-q", "-m", "c"], check=True)
            head = subprocess.run([*git, "rev-parse", "HEAD"], check=True,
                                  capture_output=True, text=True).stdout.strip()
            (root / "untracked").write_text("b")
            self.assertEqual(four_ports.source_identity(root), {"revision": head, "dirty": False})
            (root / "tracked").write_text("c")
            self.assertEqual(four_ports.source_identity(root), {"revision": head, "dirty": True})


if __name__ == "__main__":
    unittest.main()
