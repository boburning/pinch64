#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Drive a `pinch64-desktop --cartridge --control FILE` session.

Standard library only. Use it as a module (`Session`) or from the command
line:

    pinch64_control.py FILE run SCENARIO   # send each JSON line of SCENARIO
                                           # ("-" for stdin), print replies
    pinch64_control.py FILE wait           # wait until FILE is written

A session's virtual pads belong to its connection: closing the connection
(the end of `run`, or leaving `with Session(...)`) releases and detaches
them. The protocol is in crates/pinch64-desktop/README.md (Agent control).
"""

import argparse
import json
import socket
import sys
import time

DEFAULT_TIMEOUT = 60.0


class ControlError(Exception):
    """A refused request or lost session. Only matched failures have a reply."""

    def __init__(self, message, *, reply=None):
        super().__init__(message)
        self.reply = reply


def read_control_file(path, timeout=DEFAULT_TIMEOUT):
    """The control file's contents once the session has written it."""
    deadline = time.monotonic() + timeout
    while True:
        try:
            with open(path, encoding="utf-8") as file:
                return json.loads(file.read())
        except (FileNotFoundError, json.JSONDecodeError):
            if time.monotonic() >= deadline:
                raise ControlError(f"{path} was not written within {timeout} s")
            time.sleep(0.05)


class Session:
    """One control connection. Requests are answered in order."""

    def __init__(self, control_file, timeout=DEFAULT_TIMEOUT):
        info = read_control_file(control_file, timeout)
        host, port = info["address"].rsplit(":", 1)
        self._socket = socket.create_connection((host, int(port)), timeout=timeout)
        self._reader = self._socket.makefile("r", encoding="utf-8")
        self._next = 0
        self.pending = False
        try:
            self.hello = self.call("hello", token=info["token"])
        except BaseException:
            self.close()
            raise

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self):
        self._reader.close()
        self._socket.close()

    def send(self, request):
        """Send one request (a dict) and return its reply, raising
        ControlError if it was refused."""
        if self.pending:
            raise ControlError("a previous request was interrupted")
        self._next += 1
        request = dict(request, id=self._next)
        message = (json.dumps(request) + "\n").encode()
        # A cancelled send or read can leave a reply on the stream. Do not
        # mistake it for completion of a later request, including quit.
        self.pending = True
        self._socket.sendall(message)
        line = self._reader.readline()
        if not line:
            raise ControlError("the session closed the connection")
        reply = json.loads(line)
        if reply.get("id") is None and reply.get("ok") is False:
            # Busy and framing errors precede decoding a request ID.
            raise ControlError(reply.get("error", line.strip()))
        if reply.get("id") != self._next:
            raise ControlError(f"expected a reply to request {self._next}")
        self.pending = False
        if not reply.get("ok"):
            raise ControlError(reply.get("error", line.strip()), reply=reply)
        return reply

    def call(self, op, **fields):
        return self.send(dict(fields, op=op))

    def attach(self, pad, port=None):
        fields = {"pad": pad}
        if port is not None:
            fields["port"] = port
        return self.call("attach", **fields)["port"]

    def set(self, **pads):
        """Complete states by pad name, e.g. p1={"buttons": ["south"]}."""
        return self.call("set", pads=pads)

    def step(self, fields=1):
        return self.call("step", fields=fields)


def run(control_file, scenario, timeout):
    lines = sys.stdin if scenario == "-" else open(scenario, encoding="utf-8")
    with lines, Session(control_file, timeout) as session:
        print(json.dumps(session.hello), flush=True)
        for number, line in enumerate(lines, 1):
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            try:
                request = json.loads(line)
            except json.JSONDecodeError as error:
                raise ControlError(f"line {number}: {error}") from None
            if not isinstance(request, dict):
                raise ControlError(f"line {number}: a request is a JSON object")
            try:
                reply = session.send(request)
            except ControlError as error:
                if (request.get("op") == "quit" and error.reply is not None
                        and "files" in error.reply):
                    # Exit completed even though finalizing an output failed.
                    print(json.dumps(error.reply), flush=True)
                raise ControlError(
                    f"line {number} ({request.get('op')}): {error}", reply=error.reply
                ) from None
            print(json.dumps(reply), flush=True)
            if request.get("op") == "quit":
                break


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("control_file")
    parser.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT,
                        help="seconds to wait for the file or any reply")
    commands = parser.add_subparsers(dest="command", required=True)
    run_parser = commands.add_parser("run", help="send a scenario's requests")
    run_parser.add_argument("scenario", help="JSON lines, '#' comments; '-' is stdin")
    commands.add_parser("wait", help="wait for the control file")
    args = parser.parse_args()
    try:
        if args.command == "wait":
            print(json.dumps(read_control_file(args.control_file, args.timeout)))
        else:
            run(args.control_file, args.scenario, args.timeout)
    except (ControlError, OSError) as error:
        print(f"pinch64_control: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
