#!/usr/bin/env bash
# Boot AUM OS under QEMU with the bundled EDK2 (OVMF) firmware.
#
# Usage: scripts/run-qemu.sh [--timeout SECONDS] [--screenshot] [--debug]
#
# Environment:
#   AUM_QEMU_DIR     QEMU bundle root (default: ~/.local/qemu)
#   AUM_QEMU_SHIM    glibc compatibility shim (default: ~/.local/qemu-shim/libglibc238shim.so)
#   AUM_MEMORY       guest RAM (default: 1024M)
#
# The guest is headless: firmware and kernel output goes to the serial port, and
# --screenshot captures the framebuffer through the QEMU monitor (PPM -> PNG).
# --gdb        exposes a gdbstub on tcp::1234 (used by tools/gdb_watch.py).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD="$ROOT/build"
QEMU_DIR="${AUM_QEMU_DIR:-$HOME/.local/qemu}"
SHIM="${AUM_QEMU_SHIM:-$HOME/.local/qemu-shim/libglibc238shim.so}"
MEMORY="${AUM_MEMORY:-1024M}"
# AUM_GPU=none boots headless (no GOP framebuffer) to exercise the fallback path.
GPU="${AUM_GPU:-std}"

TIMEOUT=35
SCREENSHOT=0
GDB=0
# --hold N keeps the guest running N seconds after AUM-BOOT-OK, i.e. a soak test:
# the idle loop, timer and scheduler keep running while we watch for late faults.
HOLD=0
EXTRA=()
while [ $# -gt 0 ]; do
  case "$1" in
    --timeout) TIMEOUT="$2"; shift 2 ;;
    --screenshot) SCREENSHOT=1; shift ;;
    --gdb) GDB=1; shift ;;
    --hold) HOLD="$2"; shift 2 ;;
    --debug) EXTRA+=(-d int,cpu_reset -D "$BUILD/qemu-debug.log"); shift ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done

if [ ! -x "$QEMU_DIR/bin/qemu-system-x86_64" ]; then
  echo "error: QEMU not found in $QEMU_DIR (run scripts/setup-env.sh)" >&2
  exit 1
fi
if [ ! -f "$BUILD/esp/EFI/BOOT/BOOTX64.EFI" ]; then
  echo "error: $BUILD/esp/EFI/BOOT/BOOTX64.EFI missing (run scripts/build.sh)" >&2
  exit 1
fi

# Fresh, writable copy of the firmware variable store for every boot.
VARS="$BUILD/OVMF_VARS.fd"
cp "$QEMU_DIR/share/qemu/edk2-i386-vars.fd" "$VARS"

MONITOR="$BUILD/qemu-monitor.sock"
rm -f "$MONITOR" "$BUILD/serial.log"

QEMU_ENV=(env "LD_LIBRARY_PATH=$QEMU_DIR/lib")
[ -f "$SHIM" ] && QEMU_ENV+=(env "LD_PRELOAD=$SHIM")

"${QEMU_ENV[@]}" "$QEMU_DIR/bin/qemu-system-x86_64" \
  -machine q35 \
  -m "$MEMORY" \
  -smp 2 \
  -drive if=pflash,format=raw,unit=0,file="$QEMU_DIR/share/qemu/edk2-x86_64-code.fd",readonly=on \
  -drive if=pflash,format=raw,unit=1,file="$VARS" \
  -drive format=raw,file="fat:rw:$BUILD/esp" \
  -vga "$GPU" \
  -display none \
  -serial "file:$BUILD/serial.log" \
  -monitor "unix:$MONITOR,server,nowait" \
  -net none \
  -no-reboot \
  ${GDB:+-gdb tcp::1234} \
  "${EXTRA[@]}" &
QEMU_PID=$!

cleanup() {
  kill "$QEMU_PID" 2>/dev/null || true
  wait "$QEMU_PID" 2>/dev/null || true
}
trap cleanup EXIT

DEADLINE=$((SECONDS + TIMEOUT))
SHOT_TAKEN=0
while [ $SECONDS -lt $DEADLINE ]; do
  if ! kill -0 "$QEMU_PID" 2>/dev/null; then
    break
  fi
  if grep -q "AUM-BOOT-OK" "$BUILD/serial.log" 2>/dev/null; then
    if [ "$HOLD" -gt 0 ]; then
      # Soak: stay alive `HOLD` seconds past the boot marker, then report.
      sleep "$HOLD"
      DEADLINE=0
      break
    fi
    sleep 1
    break
  fi
  sleep 0.5
done

if [ "$SCREENSHOT" = "1" ] && kill -0 "$QEMU_PID" 2>/dev/null; then
  if python3 "$ROOT/tools/qemu_monitor.py" "$MONITOR" "screendump $BUILD/frame.ppm" >/dev/null 2>&1; then
    python3 "$ROOT/tools/ppm2png.py" "$BUILD/frame.ppm" "$BUILD/frame.png" 2>/dev/null && SHOT_TAKEN=1
  fi
fi

echo "===== serial log ====="
cat "$BUILD/serial.log" 2>/dev/null || echo "(no serial output)"
echo "======================"
[ "$SHOT_TAKEN" = "1" ] && echo "screenshot: $BUILD/frame.png"

if [ "$HOLD" -gt 0 ] && grep -aqE "FATAL|panic|#GP|general protection|page fault|system halted" "$BUILD/serial.log"; then
  grep -aE "FATAL|panic|#GP|general protection|page fault|system halted" "$BUILD/serial.log" | head -5
  echo "RESULT: FAIL — fault during ${HOLD}s soak after boot"
  exit 1
fi
if grep -q "AUM-BOOT-OK" "$BUILD/serial.log" 2>/dev/null; then
  if [ "$HOLD" -gt 0 ]; then
    echo "RESULT: PASS — kernel stayed healthy for ${HOLD}s after AUM-BOOT-OK"
    exit 0
  fi
  echo "RESULT: PASS — kernel reached idle (AUM-BOOT-OK)"
  exit 0
fi
echo "RESULT: FAIL — kernel did not report AUM-BOOT-OK"
exit 1
