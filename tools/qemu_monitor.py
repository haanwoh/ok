#!/usr/bin/env python3
"""Talk to the QEMU human monitor over a unix socket.

Used by scripts/run-qemu.sh to grab framebuffer screenshots for visual
verification (and, later, to drive automated input tests).

Usage: qemu_monitor.py <socket> <command> [command...]
"""
import socket
import sys
import time


def main() -> int:
    if len(sys.argv) < 3:
        print(__doc__, file=sys.stderr)
        return 2
    path, commands = sys.argv[1], sys.argv[2:]
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.settimeout(15)
    sock.connect(path)
    time.sleep(0.3)
    try:
        sock.recv(65536)
    except socket.timeout:
        pass
    for command in commands:
        sock.sendall(command.encode() + b"\n")
        time.sleep(0.4)
        try:
            sock.recv(65536)
        except socket.timeout:
            pass
    sock.close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
