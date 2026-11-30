# Security policy

diskwipe destroys data by design. A bug that lets it write to a disk it should have refused
(the Windows disk, a pagefile disk, a boot disk, a disk whose serial was not confirmed), or that
writes outside the planned ranges, is treated as a security issue.

Please report such bugs privately via
[GitHub security advisories](https://github.com/farajfarook/diskwipe/security/advisories/new)
rather than a public issue. Include the Windows version, the `diskwipe info <n>` output (you can
mask the serial) and the exact command or steps.

Only the latest release is supported.
