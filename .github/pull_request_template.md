## What and why

## Checks

- [ ] `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`, `cargo test --release` pass
- [ ] Tested on an image file / throw-away VHDX only, never a real data disk
- [ ] If this touches `src/guard.rs` or a destructive path: explained why it is still safe
