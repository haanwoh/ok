#!/usr/bin/env python3
"""Neutralise GLIBC_2.38 version requirements in an ELF64 by rewriting
.gnu.version entries that point at the GLIBC_2.38 verneed node to 1 (*global*).

The affected symbols are then resolved unversioned, which lets a LD_PRELOAD
shim provide the handful of C23/strl* symbols a newer glibc would have.
Pure stdlib ELF parsing; no external deps.
"""
import struct
import sys

SHT_GNU_VERNEED = 0x6FFFFFFE
SHT_GNU_VERSYM = 0x6FFFFFFF
VER = "GLIBC_2.38"


def u16(b, o):
    return struct.unpack_from("<H", b, o)[0]


def u32(b, o):
    return struct.unpack_from("<I", b, o)[0]


def u64(b, o):
    return struct.unpack_from("<Q", b, o)[0]


def patch(path):
    data = bytearray(open(path, "rb").read())
    if data[:4] != b"\x7fELF" or data[4] != 2:
        return 0
    shoff, shentsize, shnum, shstrndx = u64(data, 0x28), u16(data, 0x3A), u16(data, 0x3C), u16(data, 0x3E)
    secs = []
    for i in range(shnum):
        o = shoff + i * shentsize
        secs.append(dict(name=u32(data, o), type=u32(data, o + 4), off=u64(data, o + 0x18),
                         size=u64(data, o + 0x20), link=u32(data, o + 0x28)))
    strtab = secs[shstrndx]
    for s in secs:
        end = data.index(b"\0", strtab["off"] + s["name"])
        s["sname"] = data[strtab["off"] + s["name"]:end].decode()

    verneed = next((s for s in secs if s["type"] == SHT_GNU_VERNEED), None)
    versym = next((s for s in secs if s["type"] == SHT_GNU_VERSYM), None)
    if verneed is None or versym is None:
        return 0
    dstr = secs[verneed["link"]]
    target_idx = None
    off = verneed["off"]
    end = off + verneed["size"]
    while off < end:
        cnt, vn_aux, vn_next = u16(data, off + 2), u32(data, off + 8), u32(data, off + 12)
        a = off + vn_aux
        for _ in range(cnt):
            name = data[dstr["off"] + u32(data, a + 8):]
            name = name[:name.index(b"\0")].decode()
            if name == VER:
                target_idx = u16(data, a + 6)
                # mark the requirement VER_FLG_WEAK so ld.so tolerates its absence
                struct.pack_into("<H", data, a + 4, u16(data, a + 4) | 0x2)
            a += u32(data, a + 12)
        if vn_next == 0:
            break
        off += vn_next
    if target_idx is None:
        return 0
    n = versym["size"] // 2
    hits = 0
    for i in range(n):
        o = versym["off"] + i * 2
        if u16(data, o) == target_idx:
            struct.pack_into("<H", data, o, 1)
            hits += 1
    if hits:
        open(path, "wb").write(data)
    return hits


if __name__ == "__main__":
    total = 0
    for p in sys.argv[1:]:
        h = patch(p)
        if h:
            print(f"patched {p}: {h} symbol(s) unversioned")
            total += h
    print(f"total {total}")
