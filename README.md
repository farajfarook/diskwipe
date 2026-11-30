# diskwipe

[![Release](https://github.com/farajfarook/diskwipe/actions/workflows/release.yml/badge.svg)](https://github.com/farajfarook/diskwipe/actions/workflows/release.yml)
[![CI](https://github.com/farajfarook/diskwipe/actions/workflows/ci.yml/badge.svg)](https://github.com/farajfarook/diskwipe/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/farajfarook/diskwipe?sort=date&display_name=tag)](https://github.com/farajfarook/diskwipe/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Inspect, overwrite and firmware-sanitize physical disks on **Windows**, from a small native window or the command line.

diskwipe does what tools like *HDD Low Level Format Tool* really do (despite the name, they write zeros over the whole
disk), adds a firmware-level **sanitize** for SSDs, and puts strict safety rails around both.

<p align="center"><img src="docs/gui-main.png" width="720" alt="diskwipe main window"></p>

> [!WARNING]
> Wiping destroys **all data** on the selected disk and cannot be undone. Read [Safety](#safety) first.

## Download

Get **`diskwipe.exe`** from the [latest release](https://github.com/farajfarook/diskwipe/releases/latest).
It is a single ~1 MB file with no installer and no runtime to install. Every push to `main` is built and published as a release by
GitHub Actions; each release lists its changes and SHA-256 checksums
(`sha256sum -c SHA256SUMS.txt`, or `Get-FileHash diskwipe.exe` in PowerShell).

Requirements: Windows 10 or 11 (x64). Inspecting disks works as a normal user; wiping needs **administrator** rights.

## Features

| | |
|---|---|
| **List & identify** | Every `\\.\PhysicalDriveN`: model, serial, firmware, bus (NVMe, SATA, USB, …), size, partition layout, mounted volumes |
| **SMART / health** | ATA/SATA SMART attributes with thresholds, or the NVMe health log (temperature, wear, spare, errors, power-on hours) |
| **Overwrite** | Zeros, `0xFF` or random data over the whole disk, or a *quick* wipe of the first and last N MiB (MBR, both GPT headers). Optional read-back verification |
| **Firmware sanitize** | Asks the drive itself to erase (NVMe Sanitize crypto/block erase), which is the right way to wipe an SSD |
| **Safety rails** | Refuses the Windows disk, pagefile disks and boot disks, requires admin and the disk's typed serial, dry run by default in the CLI |
| **Two front ends** | A plain Win32 window (double-click) and a full CLI for scripts; both use the same code and the same checks |

## Using the window

Double-click `diskwipe.exe` (or run `diskwipe gui`).

1. Pick a disk. Details, safety findings and any **REFUSED** reasons appear below. **Read SMART / health** adds the health data.
2. Choose **Overwrite** (pattern, *quick*, *verify*) or **Firmware sanitize** (method).
3. Type the disk's serial number. **Start** only becomes clickable when every rule passes; the status line says what is missing.
4. Confirm the final *"Are you absolutely sure?"* prompt. Progress, speed and a log are shown; an overwrite can be cancelled.

If you are not an administrator, the window opens read-only with a **Restart as administrator** button.

<p align="center"><img src="docs/gui-smart.png" width="600" alt="SMART / NVMe health view"></p>

## Using the command line

```text
diskwipe list                                   # all disks
diskwipe info 1                                 # identity, layout, volumes, safety verdict, erase capabilities
diskwipe smart 1                                # SMART attributes or NVMe health log

diskwipe wipe 1                                 # DRY RUN: prints the plan, writes nothing
diskwipe wipe 1 --quick                         # plan: first + last 10 MiB only (--quick 64 for 64 MiB)
diskwipe wipe 1 --pattern random --verify       # plan: random data, then read everything back
diskwipe wipe 1 --execute                       # do it (asks for the serial)
diskwipe wipe 1 --execute --confirm-serial S3EVNX0K123456   # non-interactive

diskwipe sanitize 1                             # DRY RUN of a firmware erase
diskwipe sanitize 1 --method crypto --execute --confirm-serial S3EVNX0K123456

diskwipe wipe-file test.img --quick 8 --verify  # same engine on an image file (safe to try)
diskwipe --help                                 # everything else
```

Ctrl-C stops an overwrite after the current chunk (the disk is then only partly wiped, and diskwipe says so).
Exit code is `0` on success and `1` on any refusal or error.

## Safety

A destructive command **refuses** a disk when it:

- holds the running Windows installation, or a `pagefile.sys` / `swapfile.sys`;
- has an EFI System Partition or an active (bootable) MBR partition. Use `--allow-esp` (or the checkbox) only for a *data* disk that happens to have one;
- is smaller than 65 535 sectors, or reports no serial number.

Then it also needs:

- administrator rights;
- the disk's **serial number**, typed back exactly. This guards against picking disk 2 when you meant disk 3;
- in the CLI, `--execute` (without it you only get the plan); in the window, a final Yes/No confirmation.

The worker thread re-runs all of these checks just before it touches the disk, so the window cannot skip them.

diskwipe cannot know which of your *data* disks you meant. Check the model, size and serial before you type it.

## How it works

**Overwrite** (`wipe`):

1. Lock and dismount every volume on the disk (`FSCTL_LOCK_VOLUME`, `FSCTL_DISMOUNT_VOLUME`), keeping them locked until the end.
2. Delete the partition table (`IOCTL_DISK_DELETE_DRIVE_LAYOUT`) so Windows does not remount anything mid-wipe.
3. Write the pattern with unbuffered, write-through I/O, in chunks that grow from 1 MiB to 32 MiB while the disk keeps up.
   Errors are classified: a disappearing device stops the run, a bad range is logged and skipped.
4. Optionally read everything back and compare.
5. Ask Windows to re-read the now-empty disk (`IOCTL_DISK_UPDATE_PROPERTIES`). Initialise it again in Disk Management.

**Firmware sanitize** (`sanitize`) sends `IOCTL_STORAGE_REINITIALIZE_MEDIA`. Windows hands the erase to the drive;
for NVMe you can choose *crypto erase* (destroys the encryption key) or *block erase*. Afterwards diskwipe reads back
sample sectors and reports what they contain.

[docs/how-it-works.md](docs/how-it-works.md) has the details, including how this compares to HDD Low Level Format Tool.

## Limits

- **Overwriting an SSD is not a reliable erase.** SSDs remap writes and keep spare cells you cannot address. Use `sanitize` for SSDs.
- **Sanitize has no guarantee.** Windows documents that the result of the device erase is not guaranteed, and it only allows it on data disks (not the boot disk) outside WinPE.
- **ATA Secure Erase is not sent.** Since Windows 8 the built-in drivers only allow ATA Security commands inside WinPE.
  diskwipe still reports whether a SATA drive is *frozen* or *locked*, so you know whether a vendor tool could do it.
- USB enclosures and RAID controllers often hide SMART and refuse firmware erase.
- Hidden areas (HPA/DCO) are not removed.
- The wipe-to-real-disk path has been tested on image files and in CI, not across a wide range of hardware. Try `wipe-file` or a spare disk first.

## Building

You need Rust 1.88+ (MSVC toolchain) on Windows.

```text
cargo build --release      # target\release\diskwipe.exe
cargo test --release       # unit tests (plan maths, IDENTIFY parsing, wipe engine)
cargo clippy --all-targets -- -D warnings
```

The GUI uses plain Win32 controls through [`winsafe`](https://crates.io/crates/winsafe), and `build.rs` embeds an
application manifest (Common Controls v6, `asInvoker`), so the window looks and behaves like any other Windows tool.

Project layout:

```text
src/main.rs      CLI (clap); no arguments => window
src/gui.rs       native window
src/disk.rs      enumeration + identification
src/smart.rs     ATA SMART / NVMe health
src/volumes.rs   volumes, lock/dismount, partition layout
src/guard.rs     safety rails
src/wipe.rs      overwrite engine
src/sanitize.rs  firmware erase
src/ops.rs       operations shared by CLI and window
src/report.rs    text reports shared by CLI and window
src/win.rs       the small Win32 surface (IOCTL codes and structs)
```

## Releases

`.github/workflows/release.yml` runs on every push to `main`: fmt, clippy, tests, build, a smoke test, then a GitHub release
tagged `v<version>-build.<run>` with the exe, a zip and checksums, and release notes listing the commits since the previous
release. Bump `version` in `Cargo.toml` to start a new version line. Pull requests and other branches run `ci.yml`.

## License

[MIT](LICENSE). Provided as is, without warranty: you are responsible for what you erase.
