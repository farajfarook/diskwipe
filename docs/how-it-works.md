# How diskwipe works

## Background: what a "low level format" tool really does

diskwipe started from studying *HDD Low Level Format Tool* 4.50 (HDDGURU), a popular Windows
freeware tool. Static analysis of its executable (Ghidra 12.2, nothing executed) showed that,
despite the name, it sends no format, ATA Security Erase, SANITIZE or pass-through command.
It does this instead:

1. **Find disks.** Opens `\\.\PhysicalDrive0`, `1`, `2`, … read-only.
2. **Identify them.** `IOCTL_DISK_GET_DRIVE_GEOMETRY`, `IOCTL_DISK_GET_LENGTH_INFO`,
   `IOCTL_STORAGE_QUERY_PROPERTY` (vendor, model, serial, bus type) and the legacy SMART IOCTLs
   (`SMART_GET_VERSION`, `SMART_SEND_DRIVE_COMMAND`, `SMART_RCV_DRIVE_DATA`).
3. **Confirm**, then find every volume on that disk (`IOCTL_STORAGE_GET_DEVICE_NUMBER`) and
   `FSCTL_LOCK_VOLUME`, `FSCTL_DISMOUNT_VOLUME`, `FSCTL_ALLOW_EXTENDED_DASD_IO` each one,
   keeping the handles open for the whole run.
4. **Write zeros** from LBA 0 to the end with `SetFilePointerEx` + `WriteFile`, from a 32 MiB
   zero buffer, growing the chunk size while writes are fast, showing %, current sector and MB/s.
   A "device removed" error stops the run; other errors are logged and skipped.
   Its *quick wipe* option only writes the first ~10 MB.
5. **Refresh**: `IOCTL_DISK_UPDATE_PROPERTIES`.

So it is a zero-fill through the normal Windows raw-disk API. That is a fine way to clear a hard
disk, but it does not remove HPA/DCO areas and does not reliably erase an SSD.

## What diskwipe keeps, and what it changes

| Step | HDD LLF Tool 4.50 | diskwipe |
|---|---|---|
| Disk discovery | `\\.\PhysicalDrive0..` read-only | Same (0–63), opened with no access rights so it works without admin |
| Identity | geometry, length, storage descriptor, bus type | Same, plus partition layout and mounted volumes |
| SMART | legacy SMART IOCTLs | Same for ATA/SATA; NVMe health log via `StorageDeviceProtocolSpecificProperty` |
| Size guard | refuses < 65 535 sectors | Same |
| Confirmation | one Yes/No box | dry run by default (CLI), typed serial, admin check, final Yes/No |
| System disk | not protected | refuses the Windows disk, pagefile disks, EFI/active-partition disks |
| Volume handling | lock + dismount per volume | Same (volumes found with `IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS`) |
| Partition table | overwritten by the zero fill | deleted first (`IOCTL_DISK_DELETE_DRIVE_LAYOUT`) so nothing remounts |
| Write loop | 32 MiB zero buffer, adaptive chunks | Same idea; unbuffered + write-through I/O, sector-aligned chunks |
| Patterns | zeros | zeros, `0xFF`, random |
| Quick wipe | first ~10 MB | first **and last** N MiB, so the backup GPT header is cleared too |
| Verify | no | optional read-back |
| Cancel | yes | yes (Ctrl-C / Cancel button), reported as a partial wipe |
| SSD erase | no | `sanitize`: `IOCTL_STORAGE_REINITIALIZE_MEDIA`, NVMe crypto/block erase |

## Firmware sanitize details

`IOCTL_STORAGE_REINITIALIZE_MEDIA` (Windows 10 1607+) asks the storage driver to have the device
erase itself. With Windows 10 21H1+ / Server 2022 a `STORAGE_REINITIALIZE_MEDIA` structure can
choose the NVMe Sanitize method:

- **Crypto erase**: the drive replaces its media encryption key, so all data becomes unreadable instantly.
- **Block erase**: the drive erases every block.
- **Default**: the driver decides.

Microsoft's documentation is explicit that there is no guarantee about the result, and that the
IOCTL is limited to data disks (boot disks only under WinPE). diskwipe therefore reads back a few
sectors afterwards (start, after the GPT, middle, backup GPT, last) and reports what they contain.

Before sending it, diskwipe reads the drive's capabilities: NVMe *Identify Controller* (`SANICAP`,
`OACS`, `FNA`) or ATA *IDENTIFY* word 128 (security supported / enabled / locked / frozen).

## Why no ATA Secure Erase

Since Windows 8 the in-box ATA driver only accepts ATA Security Group commands (SET PASSWORD,
ERASE PREPARE, ERASE UNIT) inside WinPE with a Microsoft hard-coded password, and most BIOSes
*freeze* drives at boot anyway. Sending them from a normal Windows session fails, and a failed
attempt can leave a password set on the drive. diskwipe reports the frozen/locked state instead,
so you know whether a vendor tool or a boot-time utility could do it.

## Why a native Win32 window

diskwipe only runs on Windows (every operation is a Windows IOCTL), so a cross-platform UI toolkit
would add size and a non-native look for nothing. The window is built from standard Windows
controls (list views, buttons, combo box, progress bar) via `winsafe`, with a Common Controls v6
manifest, which keeps the exe around 1 MB and makes it look like any other Windows utility.
