//! Strict safety rails. Every destructive command goes through `check()`.
use crate::{disk::DiskInfo, volumes, win};
use anyhow::{Result, bail};

pub struct Overrides {
    pub allow_esp: bool,
}

#[derive(Debug, Default)]
pub struct Findings {
    pub refusals: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn is_admin() -> bool {
    unsafe { win::IsUserAnAdmin() != 0 }
}

/// WinPE sets HKLM\SYSTEM\CurrentControlSet\Control\MiniNT; its presence is visible as this dir.
pub fn is_winpe() -> bool {
    std::path::Path::new(r"X:\Windows\System32\winpeshl.exe").exists()
        && std::env::var("SystemDrive")
            .map(|d| d.eq_ignore_ascii_case("X:"))
            .unwrap_or(false)
}

pub fn assess(info: &DiskInfo, ov: &Overrides) -> Findings {
    let mut f = Findings::default();
    if volumes::windows_disk() == Some(info.number) {
        f.refusals
            .push("this disk holds the running Windows installation".into());
    }
    if volumes::pagefile_disks().contains(&info.number) {
        f.refusals
            .push("this disk holds an active pagefile/swapfile".into());
    }
    if let Ok(h) = crate::disk::open_query(info.number)
        && let Ok(l) = volumes::layout(&h)
    {
        if l.has_esp && !ov.allow_esp {
            f.refusals.push("disk has an EFI System Partition (may be a boot disk); pass --allow-esp if it is a data disk".into());
        }
        if l.has_active_mbr && !ov.allow_esp {
            f.refusals.push("disk has an active (bootable) MBR partition; pass --allow-esp if it is a data disk".into());
        }
        if l.partitions > 0 {
            f.warnings.push(format!(
                "{} layout with {} partition(s) will be destroyed",
                l.style, l.partitions
            ));
        }
    }
    if info.sectors() < 65_535 {
        f.refusals
            .push("disk is smaller than 65535 sectors (HDDLLF refuses these too)".into());
    }
    if info.serial.is_empty() {
        f.refusals
            .push("disk reports no serial number, so it cannot be confirmed by serial".into());
    }
    for v in volumes::on_disk(info.number) {
        let mp = if v.mount_points.is_empty() {
            v.guid_path.clone()
        } else {
            v.mount_points.join(", ")
        };
        f.warnings.push(format!(
            "mounted volume will be locked and dismounted: {mp}"
        ));
    }
    f
}

pub fn require_admin() -> Result<()> {
    if !is_admin() {
        bail!("administrator rights are required (run from an elevated terminal)");
    }
    Ok(())
}

pub fn serial_matches(info: &DiskInfo, typed: &str) -> bool {
    !info.serial.trim().is_empty() && typed.trim().eq_ignore_ascii_case(info.serial.trim())
}

/// Final gate used by BOTH the CLI and the GUI right before anything destructive runs:
/// re-assesses the disk, requires admin, and requires the typed serial to match.
pub fn check_destructive(info: &DiskInfo, ov: &Overrides, typed_serial: &str) -> Result<()> {
    let f = assess(info, ov);
    if let Some(r) = f.refusals.first() {
        bail!("refused: {r}");
    }
    require_admin()?;
    if !serial_matches(info, typed_serial) {
        bail!("serial confirmation does not match");
    }
    Ok(())
}

/// The serial has to be typed back exactly (case-insensitive, surrounding spaces ignored).
pub fn confirm_serial(info: &DiskInfo, given: Option<&str>) -> Result<()> {
    let want = info.serial.trim();
    let got = match given {
        Some(s) => s.trim().to_string(),
        None => {
            eprintln!();
            eprintln!(
                "Type the serial number of disk {} ({}) to confirm: ",
                info.number,
                info.display_name()
            );
            let mut s = String::new();
            std::io::stdin().read_line(&mut s)?;
            s.trim().to_string()
        }
    };
    if !got.eq_ignore_ascii_case(want) {
        bail!(
            "serial confirmation does not match (expected the serial shown by `diskwipe info {}`)",
            info.number
        );
    }
    Ok(())
}
