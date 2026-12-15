#!/usr/bin/env bash
# Reproduce the AUM OS development environment inside a sandboxed Linux host.
#
# Two problems this solves, both specific to restricted-egress environments
# (no access to static.rust-lang.org or the distribution package mirror):
#
#   1. Rust toolchain  -> installed from PyPI wheels (`arena-rust-toolchain`).
#      Extracted with the `zstandard` module because the host has no `zstd`.
#   2. QEMU + EDK2     -> installed from an npm tarball (`qemu-portable-linux-x64`),
#      which ships `qemu-system-x86_64` and the OVMF/EDK2 firmware files. That
#      build links against glibc 2.38 while Debian 12 ships 2.36, so the ELF
#      version requirements are rewritten and a small LD_PRELOAD shim supplies
#      the handful of missing C23/BSD libc entry points
#      (tools/qemu-compat/).
#
# Everything is installed under $HOME/.local, which is *not* part of the
# repository. Idempotent: re-running only reinstalls what is missing.
#
# Usage: scripts/setup-env.sh [--force]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PREFIX_DIR="${AUM_PREFIX:-$HOME/.local}"
RUST_DIR="$PREFIX_DIR/rust"
QEMU_DIR="$PREFIX_DIR/qemu"
SHIM_DIR="$PREFIX_DIR/qemu-shim"
FORCE=0
[ "${1:-}" = "--force" ] && FORCE=1

need() { command -v "$1" >/dev/null || { echo "error: required host tool '$1' is missing" >&2; exit 1; }; }
need python3
need curl
need gcc
need tar

echo "==> AUM OS environment setup"
echo "    install prefix: $PREFIX_DIR"

# ---------------------------------------------------------------- Rust ------
if [ ! -x "$RUST_DIR/prefix/bin/rustc" ] || [ "$FORCE" = 1 ]; then
  echo "==> installing Rust toolchain from PyPI wheels"
  TMP="$(mktemp -d)"
  python3 -m pip install --quiet --no-deps --target "$TMP/rt" \
    arena-rust-toolchain arena-rust-toolchain-data1 arena-rust-toolchain-data2 arena-rust-toolchain-data3
  python3 -m pip install --quiet --target "$TMP/pylibs" zstandard
  PYTHONPATH="$TMP/pylibs" python3 - "$TMP" "$RUST_DIR" <<'PY'
import io, os, sys, tarfile
from pathlib import Path
import zstandard

tmp, target = Path(sys.argv[1]), Path(sys.argv[2])
parts = []
for pkg in ("arena_rust_toolchain_data1", "arena_rust_toolchain_data2", "arena_rust_toolchain_data3"):
    d = tmp / "rt" / pkg
    parts += sorted(p for p in d.iterdir() if p.is_file() and not p.name.startswith("_"))
blob = b"".join(p.read_bytes() for p in parts)
target.mkdir(parents=True, exist_ok=True)
reader = zstandard.ZstdDecompressor().stream_reader(io.BytesIO(blob))
with tarfile.open(fileobj=reader, mode="r|") as tf:
    tf.extractall(target)
print(f"    toolchain extracted to {target}")
PY
  rm -rf "$TMP"
else
  echo "==> Rust toolchain already present"
fi

# ---------------------------------------------------------------- QEMU ------
if [ ! -x "$QEMU_DIR/bin/qemu-system-x86_64" ] || [ "$FORCE" = 1 ]; then
  echo "==> installing QEMU + EDK2 from the npm registry"
  TMP="$(mktemp -d)"
  URL="$(python3 -c 'import json,urllib.request;d=json.load(urllib.request.urlopen("https://registry.npmjs.org/qemu-portable-linux-x64"));v=d["dist-tags"]["latest"];print(d["versions"][v]["dist"]["tarball"])')"
  echo "    $URL"
  curl -sSL --retry 3 -o "$TMP/qemu.tgz" "$URL"
  mkdir -p "$TMP/pkg" && tar xzf "$TMP/qemu.tgz" -C "$TMP/pkg"
  rm -rf "$QEMU_DIR" && mv "$TMP/pkg/package" "$QEMU_DIR"
  chmod +x "$QEMU_DIR"/bin/*
  find "$QEMU_DIR" -type f \( -name "*.so*" -o -path "*/bin/qemu-system-x86_64" -o -path "*/bin/qemu-img" \) -print0 \
    | xargs -0 python3 "$ROOT/tools/qemu-compat/fixvers.py"
  rm -rf "$TMP"
else
  echo "==> QEMU already present"
fi

# ------------------------------------------------------- glibc shim --------
echo "==> building the glibc 2.38 compatibility shim"
mkdir -p "$SHIM_DIR"
gcc -O2 -fPIC -shared -o "$SHIM_DIR/libglibc238shim.so" \
  "$ROOT/tools/qemu-compat/shim.c" -Wl,--version-script="$ROOT/tools/qemu-compat/shim.ver"

cat <<EOF

Environment ready.

  Rust      : $RUST_DIR/prefix/bin/rustc  ($("$RUST_DIR/prefix/bin/rustc" -V))
  QEMU      : $QEMU_DIR/bin/qemu-system-x86_64
  EDK2/OVMF : $QEMU_DIR/share/qemu/edk2-x86_64-code.fd
  shim      : $SHIM_DIR/libglibc238shim.so

Next:
  scripts/build.sh          # build kernel + loader + BOOTX64.EFI
  scripts/run-qemu.sh       # boot it under OVMF and verify the serial log
  scripts/test.sh           # full regression (build + boot + markers)
EOF
