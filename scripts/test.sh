#!/usr/bin/env bash
# AUM OS regression suite.
#
# Levels run in order (stop on first failure unless --keep-going):
#   1. build            kernel + loader + PE conversion
#   2. artifacts        manifest, ELF/PE structural checks
#   2b. unit tests      host-side tests for the memory library
#   3. boot             QEMU + OVMF boot with serial marker assertions
#   4. screenshot       framebuffer capture (proves the GOP path works)
#
# Results are appended to build/test-results.log and summarised at the end.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD="$ROOT/build"
LOG="$BUILD/test-results.log"
KEEP_GOING=0
[ "${1:-}" = "--keep-going" ] && KEEP_GOING=1

mkdir -p "$BUILD"
PASS=0
FAIL=0
declare -a FAILED_NAMES=()

record() { # name, status, detail
  printf '%s\t%s\t%s\n' "$1" "$2" "$3" | tee -a "$LOG"
  if [ "$2" = "PASS" ]; then PASS=$((PASS + 1)); else FAIL=$((FAIL + 1)); FAILED_NAMES+=("$1"); fi
}

run_test() { # name, command
  local name="$1"; shift
  local output
  if output="$("$@" 2>&1)"; then
    record "$name" PASS "-"
  else
    record "$name" FAIL "$(echo "$output" | tail -3 | tr '\n' ' ')"
    [ "$KEEP_GOING" = 1 ] || { summary; exit 1; }
  fi
}

summary() {
  echo
  echo "===== summary: $PASS passed, $FAIL failed ====="
  for name in "${FAILED_NAMES[@]:-}"; do
    [ -n "$name" ] && echo "  FAILED: $name"
  done
}

echo "AUM OS regression run $(date -u +%Y-%m-%dT%H:%M:%SZ)" | tee -a "$LOG"

# 1. build
run_test "build" "$ROOT/scripts/build.sh"

# 2. artifact structure
test_manifest() {
  [ -f "$BUILD/manifest.txt" ] && grep -q "BOOTX64.EFI" "$BUILD/manifest.txt"
}
test_kernel_elf() {
  readelf -hW "$BUILD/aum-kernel.elf" | grep -Eq "Entry point address: +0xffffffff8"
}
test_pe_headers() {
  python3 - "$BUILD/BOOTX64.EFI" <<'PY'
import struct, sys
d = open(sys.argv[1], "rb").read()
pe = struct.unpack_from("<I", d, 0x3C)[0]
assert d[pe:pe + 4] == b"PE\0\0", "missing PE signature"
subsystem = struct.unpack_from("<H", d, pe + 24 + 68)[0]
assert subsystem == 10, f"subsystem {subsystem} is not EFI_APPLICATION"
entry = struct.unpack_from("<I", d, pe + 24 + 16)[0]
assert 0x1000 <= entry < struct.unpack_from("<I", d, pe + 24 + 56)[0], "entry point outside image"
PY
}
run_test "artifact/manifest" test_manifest
run_test "artifact/kernel-elf" test_kernel_elf
run_test "artifact/pe-headers" test_pe_headers

# 2b. host unit tests for the memory library (pure logic, no hardware)
test_unit_mem() {
  ( cd "$ROOT" && cargo test --quiet -p aum-mem --lib 2>&1 | grep -q "test result: ok" )
}
run_test "unit/mem-allocator" test_unit_mem

# 2c. host unit tests for the boot ABI (bounds on untrusted loader data)
test_unit_bootinfo() {
  ( cd "$ROOT" && cargo test --quiet -p aum-bootinfo --lib 2>&1 | grep -q "test result: ok" )
}
run_test "unit/boot-contract" test_unit_bootinfo

# 2d. host unit tests for the ELF -> PE converter's layout arithmetic
test_unit_elf2pe() {
  ( cd "$ROOT" && cargo test --quiet -p elf2pe 2>&1 | grep -q "test result: ok" )
}
run_test "unit/elf2pe" test_unit_elf2pe

# 3. boot + 4. serial markers
boot_and_check() {
  "$ROOT/scripts/run-qemu.sh" --timeout 25 --screenshot >/dev/null 2>&1 || return 1
  local log="$BUILD/serial.log"
  local marker
  for marker in \
      "AUM OS bootloader " \
      "kernel segments copied and BSS zeroed" \
      "exiting boot services and entering the kernel" \
      "AUM OS kernel " \
      "exception path verified end-to-end" \
      "GDT + TSS installed" \
      "IDT installed for vectors 0-31" \
      "memory map:" \
      "[mem] pmm self-test passed" \
      "[mem] heap:" \
      "[mem] heap self-test passed" \
      "[time] local APIC online" \
      "[time] observed " \
      "[time] timer self-test: interrupts delivered and acknowledged" \
      "[sched] self-test passed" \
      "[sched] stack reclaim verified" \
      "framebuffer: 0x" \
      "boot mark painted" \
      "AUM-BOOT-OK"; do
    grep -aFq "$marker" "$log" || { echo "missing marker: $marker"; return 1; }
  done
  # Regressions that must never appear.
  for marker in "FATAL" "kernel panic" "PANIC"; do
    if grep -aFq "$marker" "$log"; then echo "unexpected: $marker"; return 1; fi
  done
  return 0
}
run_test "boot/serial-markers" boot_and_check

test_screenshot() {
  [ -s "$BUILD/frame.png" ] && python3 - "$BUILD/frame.png" <<'PY'
import struct, sys
d = open(sys.argv[1], "rb").read()
assert d[:8] == b"\x89PNG\r\n\x1a\n"
w, h = struct.unpack(">II", d[16:24])
assert w == 1280 and h == 800, f"unexpected framebuffer size {w}x{h}"
PY
}
run_test "gfx/screenshot" test_screenshot

summary
[ "$FAIL" -eq 0 ]
