# Contributing

Issues and pull requests are welcome.

- Windows only. Build with Rust 1.88+ (MSVC): `cargo build --release`.
- Before opening a PR run: `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`, `cargo test --release`.
- **Never test wipes on a disk you care about.** Use `diskwipe wipe-file <image>`, or attach a
  throw-away VHDX (Disk Management -> Action -> Create VHD) and target its disk number.
- Safety rails live in `src/guard.rs`. Changes that loosen them need a clear reason in the PR.
- Every destructive path (CLI and window) must go through `guard::check_destructive`.
- Merges to `main` are released automatically, so keep `main` releasable.
