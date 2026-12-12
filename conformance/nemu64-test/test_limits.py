# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise walker host timeouts with local Python subprocesses."""

import os
import select
import subprocess
import sys
import textwrap
import unittest

from walk import run_command


class RunCommandTests(unittest.TestCase):
    def test_success_returns_captured_text(self):
        command = [
            sys.executable, "-c",
            "import sys; print('build output'); print('build detail', file=sys.stderr)",
        ]
        process = run_command(command, phase="building the ROM", timeout=2)
        self.assertIsInstance(process, subprocess.CompletedProcess)
        self.assertEqual(process.args, command)
        self.assertEqual(process.returncode, 0)
        self.assertEqual(process.stdout.splitlines(), ["build output"])
        self.assertEqual(process.stderr.splitlines(), ["build detail"])

    @unittest.skipUnless(os.name == "posix", "requires POSIX process groups")
    def test_timeout_reports_output_and_stops_the_process_group(self):
        grandchild = textwrap.dedent("""\
            import os, select, sys

            release_fd, process_group = map(int, sys.argv[1:])
            assert os.getpgrp() == process_group
            print('runner stdout beginning ' + 'x' * 4096, flush=True)
            print('runner stderr beginning ' + 'x' * 4096, file=sys.stderr, flush=True)
            print('runner stdout tail', flush=True)
            print('runner stderr tail', file=sys.stderr, flush=True)
            # Let a runner that kills only the leader drain its output.
            with open(os.devnull, 'wb') as sink:
                os.dup2(sink.fileno(), 1)
                os.dup2(sink.fileno(), 2)
            select.select([release_fd], [], [], 5)
            """)
        leader = textwrap.dedent("""\
            import os, select, subprocess, sys

            grandchild, release_fd, liveness_fd = sys.argv[1:]
            assert os.getsid(0) == os.getpid()
            subprocess.Popen(
                [sys.executable, '-c', grandchild, release_fd, str(os.getpid())],
                pass_fds=(int(release_fd), int(liveness_fd)),
            )
            select.select([int(release_fd)], [], [], 5)
            """)

        release_read, release_write = os.pipe()
        liveness_read, liveness_write = os.pipe()
        with open(liveness_read, "rb") as reader, open(liveness_write, "wb") as writer:
            try:
                command = [
                    sys.executable, "-c", leader, grandchild,
                    str(release_read), str(liveness_write),
                ]
                with self.assertRaises(SystemExit) as error:
                    run_command(
                        command, phase="running Pinch64", timeout=1,
                        pass_fds=(release_read, liveness_write),
                    )
                message = str(error.exception)
                self.assertIn("running Pinch64", message)
                self.assertIn("host timeout", message)
                self.assertIn("runner stdout tail", message)
                self.assertIn("runner stderr tail", message)
                self.assertNotIn("runner stdout beginning", message)
                self.assertNotIn("runner stderr beginning", message)

                # Both children inherited the write end. Require EOF before
                # releasing any child that survived the host timeout.
                writer.close()
                ready, _, _ = select.select([reader], [], [], 1)
                self.assertTrue(ready, "a child still holds the pipe after host timeout")
                self.assertEqual(reader.read(1), b"")
            finally:
                os.close(release_write)
                os.close(release_read)


if __name__ == "__main__":
    unittest.main()
