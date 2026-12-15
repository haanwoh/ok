#!/usr/bin/env python3
"""Type a string into a QEMU guest through the human monitor (`sendkey`).

Used by the AUM OS test harness to drive the UEFI shell and, later, the OS's own
input stack, without needing a graphical session.

Usage: qemu_type.py <monitor-socket> "<text>" [--delay SECONDS]
"""
import socket
import sys
import time

KEYMAP = {
    ":": "shift-semicolon",
    "\\": "backslash",
    "/": "slash",
    ".": "dot",
    "-": "minus",
    "_": "shift-minus",
    " ": "spc",
    "\n": "ret",
    ";": "semicolon",
    "=": "equal",
    "%": "shift-5",
}


def keyname(ch: str) -> str:
    if ch in KEYMAP:
        return KEYMAP[ch]
    if ch.isdigit():
        return ch
    if ch.isalpha():
        return ch.lower() if ch.islower() else "shift-" + ch.lower()
    raise SystemExit(f"no key mapping for {ch!r}")


class Monitor:
    def __init__(self, path: str):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(10)
        self.sock.connect(path)
        time.sleep(0.3)
        self._drain()

    def _drain(self):
        try:
            self.sock.recv(65536)
        except (socket.timeout, OSError):
            pass

    def send(self, command: str):
        self.sock.sendall(command.encode() + b"\n")
        time.sleep(0.15)
        self._drain()

    def type_text(self, text: str, delay: float = 0.04):
        for ch in text:
            self.send(f"sendkey {keyname(ch)}")
            time.sleep(delay)

    def close(self):
        self.sock.close()


def main() -> int:
    if len(sys.argv) < 3:
        print(__doc__, file=sys.stderr)
        return 2
    path = sys.argv[1]
    text = sys.argv[2]
    delay = 0.04
    if "--delay" in sys.argv:
        delay = float(sys.argv[sys.argv.index("--delay") + 1])
    monitor = Monitor(path)
    monitor.type_text(text, delay)
    monitor.close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
