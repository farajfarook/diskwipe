# Changelog

Every push to `main` is published as a release `v<version>-build.<run>`; its release notes list the
individual commits. This file records the notable changes per version.

## 0.1.0

First public version.

- `list`, `info`, `smart`: disk enumeration and identification, ATA SMART attributes, NVMe health log.
- `wipe`: zero / `0xFF` / random overwrite, quick mode (first and last N MiB), read-back verify,
  volume lock/dismount, partition-table delete, adaptive chunk size, Ctrl-C cancel.
- `sanitize`: firmware erase via `IOCTL_STORAGE_REINITIALIZE_MEDIA`, NVMe crypto/block erase,
  capability and ATA-security reporting, read-back sample.
- `wipe-file`: the same engine on an image file.
- Safety rails: refuses the Windows, pagefile, EFI/active-partition and tiny disks; admin and typed
  serial required; dry run by default in the CLI.
- Native Win32 window (no arguments or `diskwipe gui`) with the same checks as the CLI.
- GitHub Actions: CI on pull requests, automatic release on every push to `main`.
