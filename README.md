# diskwipe

Rust CLI (Windows) that re-implements what **HDD Low Level Format Tool 4.50** actually does
(see `../HDDLLF-analysis.md`), plus a firmware-level erase and strict safety rails.

```
diskwipe list                              # all \\.\PhysicalDriveN
diskwipe info 1                            # identity, layout, volumes, safety verdict, erase capabilities
diskwipe smart 1                           # ATA SMART attributes or NVMe health log
diskwipe wipe 1 [--quick [MIB]] [--pattern zero|ones|random] [--verify]          # dry run
diskwipe wipe 1 --execute [--confirm-serial SERIAL]                             # does it (admin)
diskwipe sanitize 1 [--method default|crypto|block] [--timeout 3600]            # dry run
diskwipe sanitize 1 --execute --confirm-serial SERIAL                           # does it (admin)
diskwipe wipe-file test.img [--quick 8] [--verify]                              # same engine on a file
```

## Mapping to the original

| HDDLLF 4.50 (decompiled) | diskwipe |
|---|---|
| `FUN_004f08ec` loops `\\.\PhysicalDrive0..` with `CreateFileW(GENERIC_READ)` | `disk::list` (0..63, query-only open, no admin needed) |
| `FUN_004e92f0`: geometry `0x70000`, length `0x7405c`, `STORAGE_QUERY_PROPERTY 0x2d1400`, bus-type table `FUN_004e8eac` | `disk::identify`, `disk::bus_name` |
| SMART `0x74080` / `0x7c084` / `0x7c088`, attr+threshold read | `smart::ata_*` (same IOCTLs); NVMe via `StorageDeviceProtocolSpecificProperty` health log |
| "smaller than 65535 sectors" refusal `FUN_004ef73c` | kept in `guard::assess` |
| Yes/No "Are you absolutely sure..." | dry run by default + `--execute` + serial confirmation + admin check |
| lock volumes: `0x2d1080` match → `FSCTL_LOCK_VOLUME`, `FSCTL_DISMOUNT_VOLUME`, `FSCTL_ALLOW_EXTENDED_DASD_IO`, handles held | `volumes::lock_and_dismount` (uses `IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS`) |
| `FUN_004f1c54`: 32 MiB zero buffer, `SetFilePointerEx`+`WriteFile`, chunk doubles while fast, %/sector/MB/s, error-code switch | `wipe::run` (same), unbuffered + write-through I/O |
| "quick" = first ~10 MB only | `--quick` wipes first **and last** N MiB (clears GPT backup header too) |
| `IOCTL_DISK_UPDATE_PROPERTIES 0x70140` at the end | same, plus `IOCTL_DISK_DELETE_DRIVE_LAYOUT` before writing |
| — (no secure erase) | `sanitize`: `IOCTL_STORAGE_REINITIALIZE_MEDIA`, NVMe crypto/block erase, ATA security state report |
| — | `--verify` read-back, `--pattern`, Ctrl-C cancel |

## Safety rails (strict)

A destructive command refuses when the disk:
- holds the running Windows directory, or a `pagefile.sys`/`swapfile.sys`;
- has an EFI System Partition or an active MBR partition (override with `--allow-esp` for data disks only);
- is under 65 535 sectors, or reports no serial number.

Then it needs `--execute`, an elevated terminal, and the disk's exact serial (typed or `--confirm-serial`).

## Limits (be honest about these)

- **Overwrite on SSDs** does not reach over-provisioned/remapped cells. Use `sanitize` for SSDs.
- **`sanitize`**: Windows hands the erase to the device and documents no guarantee of the result;
  it is limited to data disks outside WinPE. A sample of sectors is read back afterwards.
- **ATA Security Erase** is not sent: since Windows 8 the inbox stack only allows ATA Security
  commands under WinPE with a Microsoft hard-coded password. `info`/`sanitize` report whether the
  drive is frozen/locked so you know if a vendor tool or WinPE erase is viable.
- USB bridges and RAID controllers often hide SMART and refuse firmware erase.
- HPA/DCO hidden areas are not removed (neither did HDDLLF).

## Build / test

```
cargo build --release        # target\release\diskwipe.exe
cargo test --release         # plan maths, IDENTIFY parsing, engine on an in-memory target
```
Safe end-to-end test without touching a disk: create an image and use `wipe-file`, or attach a
VHDX (Disk Management → Create VHD) and run `wipe <n>` against the new disk number.
