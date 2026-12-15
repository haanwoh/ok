# BUILD_INSTRUCTIONS — AUM OS

## 1. Host requirements

| Requirement | Version used | Notes |
|---|---|---|
| Linux x86-64 | Debian 12 | any modern distro works |
| Rust | 1.97.0 (bundled in this environment) | no nightly features are used |
| `rust-lld` | ships with the toolchain | used for the freestanding link step |
| Python 3 | 3.11 | build orchestration, PE/ELF tools, QEMU monitor |
| QEMU + EDK2 | 11.0.2 / edk2-x86_64 | only for running, not for building |
| `gcc` | 12 | builds the glibc shim for QEMU on this host only |

No `nasm`, `mtools`, `xorriso`, `lld-link`, `objcopy` or libc headers are
required for the OS image itself.

## 2. One-time environment setup

```bash
scripts/setup-env.sh
```

Installs, under `$HOME/.local` (never inside the repository):

* Rust toolchain from the `arena-rust-toolchain` PyPI wheels, extracted with the
  `zstandard` module (`zstd` is absent).
* QEMU + EDK2 from the `qemu-portable-linux-x64` npm tarball.
* `tools/qemu-compat/fixvers.py` rewrites the glibc-2.38 version requirements of
  the QEMU binaries to 2.36, and a small `LD_PRELOAD` shim supplies the few
  missing symbols. This is a *host tooling* workaround; on a normal distribution
  `apt install qemu-system-x86 ovmf` replaces all of it.

Add the toolchain to `PATH` (the scripts do this themselves if needed):

```bash
export PATH=$HOME/.local/rust/prefix/bin:$PATH
```

## 3. Build

```bash
scripts/build.sh            # release (default)
scripts/build.sh debug      # opt-level 0 + debug info
```

Produces:

| Artifact | Purpose |
|---|---|
| `build/aum-support.o` | freestanding `memcpy`/`memset`/… (Rust, `--emit=obj`) |
| `build/aum-kernel.elf` | kernel, linked at `0xffffffff80100000`, entry `_start` |
| `build/aum-loader.elf` | UEFI loader (ELF, `0x10001000`) |
| `build/BOOTX64.EFI` | loader converted to PE32+ by `tools/elf2pe` |
| `build/esp/` | staged ESP tree: `EFI/BOOT/{BOOTX64.EFI,kernel.elf}`, `startup.nsh` |
| `build/manifest.txt` | sizes, hashes, entry points — the build's identity |

The build is deterministic given the toolchain: no timestamps or random ordering
are embedded (the PE converter writes fixed section contents).

## 4. Run and test

```bash
scripts/run-qemu.sh                 # boot, print serial log, PASS/FAIL on AUM-BOOT-OK
scripts/run-qemu.sh --timeout 40 --screenshot --debug
scripts/test.sh                     # build + structure + boot + screenshot (regression)
scripts/test.sh --keep-going
```

`run-qemu.sh` uses `-machine q35 -m 1G -smp 2 -vga std`, a fresh copy of the
firmware variable store per run, COM1 redirected to `build/serial.log`, and an
HMP socket at `build/qemu-monitor.sock` (used for `screendump`).

## 5. Release artifacts (planned, P15)

```
build/release/aum-os-<version>/
  BOOTX64.EFI
  EFI/BOOT/kernel.elf
  manifest.txt        # build id, sizes, sha256, toolchain versions
  README.txt          # how to write the image to a USB stick
```

Until `scripts/make-image.sh` exists (see `NEXT_ACTIONS.md` §5), external media
must be created with the user's own tools — AUM OS never writes to a block device
by itself.

## 6. Troubleshooting

| Symptom | Cause / fix |
|---|---|
| `RESULT: FAIL — no AUM-BOOT-OK` | read `build/serial.log`; the last line names the failing stage |
| Firmware drops to `Shell>` | the ESP tree is missing `EFI/BOOT/BOOTX64.EFI` (re-run `build.sh`) |
| `#GP` immediately after entry | check GDT descriptors (limit/flags) and the IST invariant (ADR-0005) |
| QEMU fails with `GLIBC_2.38 not found` | `scripts/setup-env.sh` must run the fixvers pass and the harness must preload the shim |
| `error: could not compile` about `efiapi` | all firmware calls must use `extern "efiapi"` (Win64 ABI) |
