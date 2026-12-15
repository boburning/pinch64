# SPDX-License-Identifier: GPL-3.0-or-later
"""The four-port runner as a supervisor of a desktop that stops responding.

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

import four_ports

STAND_IN = textwrap.dedent("""\
    import json, os, socket, sys, time
    hang = sys.argv[-1]
    endpoint = sys.argv[sys.argv.index("--control") + 1]
    with open(os.path.join(os.path.dirname(endpoint), "stand-in.pid"), "w") as file:
        file.write(str(os.getpid()))
    if hang == "startup":
        time.sleep(3600)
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
    reader.readline()
    time.sleep(3600)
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
            args = argparse.Namespace(timeout=1.0)
            # Another process the runner does not own must survive.
            bystander = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])
            self.addCleanup(bystander.wait)
            self.addCleanup(bystander.kill)
            started = time.monotonic()
            # Either the process timer or the session's socket deadline,
            # which ends just before it, can fire first. main() reports both
            # as timed_out.
            with self.assertRaises((four_ports.Incomplete, TimeoutError)) as caught:
                four_ports.launch(args, report, directory, desktop, hang, None)
            elapsed = time.monotonic() - started
            pid = int((directory / "stand-in.pid").read_text())
            if isinstance(caught.exception, four_ports.Incomplete):
                self.assertEqual(caught.exception.outcome, "timed_out")
            self.assertLess(elapsed, 30)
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


if __name__ == "__main__":
    unittest.main()
