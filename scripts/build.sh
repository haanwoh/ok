#!/usr/bin/env bash
# AUM OS build: kernel ELF, UEFI loader ELF -> PE32+, and a bootable ESP tree.
#
# Usage: scripts/build.sh [debug|release]
# Env:   AUM_RUST_PREFIX  path to the Rust toolchain (…/prefix/bin)
#
# Outputs (all under build/):
#   aum-kernel.elf          linked kernel image
#   aum-loader.elf          linked loader (ELF stage of the UEFI build)
#   BOOTX64.EFI             UEFI application image
#   esp/EFI/BOOT/…          EFI System Partition tree used by QEMU and USB images
#   manifest.txt            sizes + checksums of every artifact
set -euo pipefail

MODE="${1:-release}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PREFIX="${AUM_RUST_PREFIX:-$HOME/.local/rust/prefix}"
export PATH="$PREFIX/bin:$PATH"
LLD="$PREFIX/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld"

if ! command -v rustc >/dev/null; then
  echo "error: rustc not found (run scripts/setup-env.sh first, or set AUM_RUST_PREFIX)" >&2
  exit 1
fi

TARGET=x86_64-unknown-linux-gnu
BUILD="$ROOT/build"
mkdir -p "$BUILD/esp/EFI/BOOT"

if [ "$MODE" = "debug" ]; then
  CARGO_FLAGS=()
  PROFILE_DIR=debug
else
  CARGO_FLAGS=(--release)
  PROFILE_DIR=release
fi

# Shared freestanding flags:
#   panic=abort        no unwinder in a kernel
#   relocation-model=static, code-model=kernel
#   no-redzone         interrupts must not clobber leaf-function scratch space
#   force-frame-pointers for reliable crash backtraces
KERNEL_RUSTFLAGS="-C panic=abort -C relocation-model=static -C code-model=kernel \
-C no-redzone=yes -C force-frame-pointers=yes -C opt-level=2 -C debuginfo=1"

echo "==> building freestanding runtime support"
# Compiled to a plain object file and linked into every boot stage: the crate
# deliberately carries no panic handler so each stage can define its own.
rustc --edition 2021 --crate-type lib --emit=obj -C panic=abort -C opt-level=2 \
  -C relocation-model=static -o "$BUILD/aum-support.o" "$ROOT/libraries/support/src/lib.rs"

echo "==> building kernel (${MODE})"
( cd "$ROOT" && RUSTFLAGS="$KERNEL_RUSTFLAGS" cargo build -p aum-kernel "${CARGO_FLAGS[@]}" --target "$TARGET" )

echo "==> linking kernel ELF"
# aum-support is linked explicitly (after the kernel archive) so the C-library
# stand-ins (memcpy/memset/...) are always pulled in.
"$LLD" -flavor gnu -T "$ROOT/kernel/linker.ld" -static --no-dynamic-linker -z noexecstack \
  --image-base=0 -o "$BUILD/aum-kernel.elf" \
  "$BUILD/aum-support.o" \
  "$ROOT/target/$TARGET/$PROFILE_DIR/libaum_kernel.a"

echo "==> building UEFI loader (${MODE})"
# The loader must stay position independent: PIC + no red zone (firmware
# callbacks are entered with an unknown stack alignment).
LOADER_RUSTFLAGS="-C panic=abort -C relocation-model=pic -C no-redzone=yes -C opt-level=2 \
-C debuginfo=1 -C force-frame-pointers=no"
( cd "$ROOT" && RUSTFLAGS="$LOADER_RUSTFLAGS" cargo build -p aum-loader "${CARGO_FLAGS[@]}" --target "$TARGET" )

echo "==> linking loader ELF"
"$LLD" -flavor gnu -T "$ROOT/boot/uefi-loader/linker.ld" -static --no-dynamic-linker \
  -z noexecstack --emit-relocs -o "$BUILD/aum-loader.elf" \
  "$BUILD/aum-support.o" \
  "$ROOT/target/$TARGET/$PROFILE_DIR/libaum_loader.a"

echo "==> converting loader to PE32+"
( cd "$ROOT" && cargo run --quiet -p elf2pe --target "$TARGET" "${CARGO_FLAGS[@]}" -- \
    "$BUILD/aum-loader.elf" "$BUILD/BOOTX64.EFI" )

echo "==> staging EFI System Partition tree"
cp "$BUILD/BOOTX64.EFI" "$BUILD/esp/EFI/BOOT/BOOTX64.EFI"
cp "$BUILD/aum-kernel.elf" "$BUILD/esp/EFI/BOOT/kernel.elf"
# Fallback boot path: firmware that does not auto-run \EFI\BOOT\BOOTX64.EFI
# still executes startup.nsh from the removable volume (also used by the test
# harness to surface firmware load errors on the serial console).
printf '@echo -off\r\n\\EFI\\BOOT\\BOOTX64.EFI\r\n' > "$BUILD/esp/startup.nsh"

echo "==> writing manifest"
{
  echo "AUM OS build manifest"
  echo "mode: $MODE"
  echo "rustc: $(rustc -V)"
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo
  for f in aum-kernel.elf aum-loader.elf BOOTX64.EFI; do
    printf '%-18s %8s bytes  sha256=%s\n' "$f" "$(stat -c%s "$BUILD/$f")" "$(sha256sum "$BUILD/$f" | cut -d' ' -f1)"
  done
} > "$BUILD/manifest.txt"
cat "$BUILD/manifest.txt"
