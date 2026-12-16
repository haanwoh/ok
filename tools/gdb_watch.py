#!/usr/bin/env python3
"""Minimal GDB remote-serial-protocol client: set a hardware watchpoint and
report the instruction that triggered it.

Written because no gdb binary is available in this environment but QEMU's
gdbstub is, and the only way to find a silent memory-corruption writer is to
catch it in the act.

Usage:
    scripts/run-qemu.sh --gdb &          # starts QEMU with -gdb tcp::1234
    python3 tools/gdb_watch.py --address 0xffffffff801880f0 --size 8

Prints the stop reason, RIP, and the faulting address reported by the stub.
Exit code 0 means the watchpoint fired; 2 means it never did (timeout).
"""

from __future__ import annotations

import argparse
import socket
import sys
import time

REG_NAMES_X86_64 = [
    "rax", "rbx", "rcx", "rdx", "rsi", "rdi", "rbp", "rsp",
    "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15",
    "rip", "eflags", "cs", "ss", "ds", "es", "fs", "gs",
]


def checksum(payload: str) -> str:
    return f"{sum(payload.encode()) & 0xFF:02x}"


class Rsp:
    def __init__(self, host: str, port: int, timeout: float = 60.0, verbose: bool = False) -> None:
        self.verbose = verbose
        deadline = time.time() + 15
        last_error: Exception | None = None
        while time.time() < deadline:
            try:
                self.sock = socket.create_connection((host, port), timeout=5)
                break
            except OSError as exc:  # QEMU may not be listening yet.
                last_error = exc
                time.sleep(0.2)
        else:
            raise SystemExit(f"could not connect to gdbstub: {last_error}")
        self.sock.settimeout(timeout)
        self.buffer = b""
        # Negotiate features first. (Sending a bare ack before the first packet
        # makes QEMU's stub wait for a packet it never sent.)
        self.send("qSupported:multiprocess+;swbreak+;hwbreak+")
        self._read_packet()

    def send(self, payload: str) -> None:
        packet = f"${payload}#{checksum(payload)}"
        if self.verbose:
            print(f">> {payload!r}")
        self.sock.sendall(packet.encode())

    def _read_packet(self) -> str:
        # Skip acks ('+'), noise, and interleaved output ('O...').
        while True:
            while not self.buffer:
                chunk = self.sock.recv(4096)
                if not chunk:
                    raise SystemExit("connection closed by stub")
                self.buffer += chunk
            start = self.buffer.find(b"$")
            if start < 0:
                self.buffer = b""
                continue
            end = self.buffer.find(b"#", start)
            if end < 0 or len(self.buffer) < end + 3:
                continue
            payload = self.buffer[start + 1:end].decode(errors="replace")
            self.buffer = self.buffer[end + 3:]
            if self.verbose:
                print(f"<< {payload!r}")
            # QEMU emits console output as 'O<hex>'; 'OK' is a plain ack.
            if payload.startswith("O") and payload != "OK":
                continue
            return payload

    def command(self, payload: str) -> str:
        self.send(payload)
        return self._read_packet()

    def resume_until_stop(self) -> str:
        self.send("c")
        while True:
            packet = self._read_packet()
            if packet and packet[0] in "TSWX":
                return packet

    def read_registers(self) -> dict[str, int]:
        raw = self.command("g")
        values: dict[str, int] = {}
        for index, name in enumerate(REG_NAMES_X86_64):
            slot = raw[index * 16:(index + 1) * 16]
            if len(slot) < 16:
                break
            # Little-endian register payload.
            values[name] = int.from_bytes(bytes.fromhex(slot), "little")
        return values

    def close(self) -> None:
        try:
            self.send("D")
            self.sock.close()
        except OSError:
            pass


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=1234)
    parser.add_argument("--address", required=True, help="virtual address to watch")
    parser.add_argument("--size", type=int, default=8, choices=[1, 2, 4, 8])
    parser.add_argument("--timeout", type=float, default=60.0)
    parser.add_argument("--verbose", action="store_true", help="dump raw RSP traffic")
    parser.add_argument("--skip", type=int, default=0,
                        help="continue past this many watchpoint hits (legitimate writes)")
    args = parser.parse_args()

    address = int(args.address, 0)
    rsp = Rsp(args.host, args.port, timeout=args.timeout, verbose=args.verbose)

    # Start QEMU with `-S` so the guest is paused here and the watchpoint is
    # installed before anything executes.
    reply = rsp.command(f"Z2,{address:x},{args.size:x}")
    if reply != "OK":
        print(f"stub rejected watchpoint: {reply!r}", file=sys.stderr)
        rsp.close()
        return 2

    print(f"watchpoint armed: write to {address:#x} ({args.size} bytes)")
    for hit in range(args.skip):
        stop = rsp.resume_until_stop()
        rip_skip = rsp.read_registers().get("rip", 0)
        print(f"hit {hit + 1} (skipped) at rip={rip_skip:#x}")
    stop = rsp.resume_until_stop()
    print(f"stop packet: {stop}")

    registers = rsp.read_registers()
    # Dump the instruction bytes at the stop PC so the writer can be identified
    # even without a disassembler attached.
    rip_for_dump = registers.get("rip")
    if rip_for_dump is not None:
        raw = rsp.command(f"m{rip_for_dump:x},16")
        if len(raw) >= 32 and all(c in "0123456789abcdef" for c in raw[:32]):
            print(f"insn bytes @ {rip_for_dump:#x}: {bytes.fromhex(raw[:32]).hex(' ')}")
    rip = registers.get("rip")
    print(f"rip = {rip:#018x}" if rip is not None else "rip unavailable")
    for name in ("rsp", "rdi", "rsi", "rax", "rcx", "rdx"):
        if name in registers:
            print(f"{name} = {registers[name]:#018x}")

    rsp.command(f"z2,{address:x},{args.size:x}")
    rsp.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
