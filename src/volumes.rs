//! Volumes on a disk + lock/dismount (HDDLLF FUN_004ed91c) + safety facts for the guard.
use crate::win::*;
use anyhow::{Context, Result};

#[derive(Debug, Clone)]
pub struct Volume {
    /// \\?\Volume{GUID}\
    pub guid_path: String,
    /// "C:\", "D:\Mount\", ...
    pub mount_points: Vec<String>,
    pub disks: Vec<u32>,
}

fn volume_disks(guid_path: &str) -> Vec<u32> {
    // CreateFile wants the volume path without the trailing backslash.
    let p = guid_path.trim_end_matches('\\');
    let Ok(h) = open(p, 0, 0) else { return vec![] };
    let mut out = vec![0u8; 8 + 32 * std::mem::size_of::<DISK_EXTENT>()];
    let Ok(_) = ioctl(&h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[], &mut out) else {
        return vec![];
    };
    let count = u32::from_le_bytes([out[0], out[1], out[2], out[3]]) as usize;
    (0..count.min(32))
        .map(|i| {
            read_pod::<DISK_EXTENT>(&out, 8 + i * std::mem::size_of::<DISK_EXTENT>()).DiskNumber
        })
        .collect()
}

fn mount_points(guid_path: &str) -> Vec<String> {
    let w = wide(guid_path);
    let mut buf = vec![0u16; 4096];
    let mut ret = 0u32;
    if unsafe {
        GetVolumePathNamesForVolumeNameW(w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32, &mut ret)
    } == 0
    {
        return vec![];
    }
    buf.split(|&c| c == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

pub fn all() -> Vec<Volume> {
    let mut v = Vec::new();
    let mut name = vec![0u16; 260];
    let h = unsafe { FindFirstVolumeW(name.as_mut_ptr(), name.len() as u32) };
    if h == INVALID_HANDLE_VALUE {
        return v;
    }
    loop {
        let g = from_wide(&name);
        v.push(Volume {
            mount_points: mount_points(&g),
            disks: volume_disks(&g),
            guid_path: g,
        });
        name.iter_mut().for_each(|c| *c = 0);
        if unsafe { FindNextVolumeW(h, name.as_mut_ptr(), name.len() as u32) } == 0 {
            break;
        }
    }
    unsafe { FindVolumeClose(h) };
    v
}

pub fn on_disk(disk: u32) -> Vec<Volume> {
    all()
        .into_iter()
        .filter(|v| v.disks.contains(&disk))
        .collect()
}

/// Disk that holds the Windows directory (e.g. C:\Windows) — the hard "never wipe" rail.
pub fn windows_disk() -> Option<u32> {
    let mut buf = vec![0u16; 260];
    let n = unsafe { GetSystemWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    if n == 0 {
        return None;
    }
    let win = from_wide(&buf);
    let drive = win.get(..2)?.to_ascii_uppercase(); // "C:"
    all()
        .into_iter()
        .find(|v| {
            v.mount_points
                .iter()
                .any(|m| m.to_ascii_uppercase().starts_with(&drive))
        })
        .and_then(|v| v.disks.first().copied())
}

/// Disks that hold a pagefile (drive letters from the PagingFiles registry value are not
/// readable without advapi; we check for pagefile.sys / swapfile.sys on each mount point).
pub fn pagefile_disks() -> Vec<u32> {
    let mut d = Vec::new();
    for v in all() {
        if v.mount_points.iter().any(|m| {
            std::path::Path::new(&format!("{m}pagefile.sys")).exists()
                || std::path::Path::new(&format!("{m}swapfile.sys")).exists()
        }) {
            d.extend(v.disks.iter().copied());
        }
    }
    d.sort();
    d.dedup();
    d
}

/// GPT partition type GUID for the EFI System Partition: C12A7328-F81F-11D2-BA4B-00A0C93EC93B
const ESP_GUID: [u8; 16] = [
    0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B,
];

#[derive(Debug, Default, Clone)]
pub struct LayoutFacts {
    pub style: &'static str,
    pub partitions: u32,
    pub has_esp: bool,
    pub has_active_mbr: bool,
}

/// Reads DRIVE_LAYOUT_INFORMATION_EX; detects ESP (GPT) and active (bootable) MBR partitions.
pub fn layout(h: &Handle) -> Result<LayoutFacts> {
    let mut out = vec![0u8; 48 + 128 * 144];
    ioctl(h, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, &[], &mut out)
        .context("IOCTL_DISK_GET_DRIVE_LAYOUT_EX")?;
    let style = u32::from_le_bytes(out[0..4].try_into()?);
    let count = u32::from_le_bytes(out[4..8].try_into()?);
    // DRIVE_LAYOUT_INFORMATION_EX: PartitionStyle(4) PartitionCount(4) union(40) then entries (144 each).
    let mut f = LayoutFacts {
        style: match style {
            0 => "MBR",
            1 => "GPT",
            _ => "RAW",
        },
        ..Default::default()
    };
    for i in 0..count.min(128) as usize {
        let e = 48 + i * 144;
        // PARTITION_INFORMATION_EX: Style(4) pad(4) Start(8) Len(8) Number(4) Rewrite(1) IsService(1) pad(2) union @32
        let pstyle = u32::from_le_bytes(out[e..e + 4].try_into()?);
        let len = i64::from_le_bytes(out[e + 16..e + 24].try_into()?);
        if len == 0 {
            continue;
        }
        f.partitions += 1;
        let u = e + 32;
        if pstyle == 1 && out[u..u + 16] == ESP_GUID {
            f.has_esp = true;
        }
        // PARTITION_INFORMATION_MBR: PartitionType(1) BootIndicator(1) ...
        if pstyle == 0 && out[u + 1] != 0 {
            f.has_active_mbr = true;
        }
    }
    Ok(f)
}

/// Lock + dismount every volume on `disk`; handles are returned and must stay alive for the
/// whole wipe (dropping them releases the lock), exactly like HDDLLF keeps DAT_00505e74.
pub fn lock_and_dismount(disk: u32, log: &mut dyn FnMut(String)) -> Result<Vec<Handle>> {
    let mut held = Vec::new();
    for v in on_disk(disk) {
        let p = v.guid_path.trim_end_matches('\\').to_string();
        let label = v.mount_points.first().cloned().unwrap_or_else(|| p.clone());
        let h = open(&p, GENERIC_READ | GENERIC_WRITE, 0)
            .with_context(|| format!("open volume {label}"))?;
        ioctl_none(&h, FSCTL_LOCK_VOLUME).with_context(|| {
            format!("lock {label} (close any programs or Explorer windows using it)")
        })?;
        ioctl_none(&h, FSCTL_DISMOUNT_VOLUME).with_context(|| format!("dismount {label}"))?;
        let _ = ioctl_none(&h, FSCTL_ALLOW_EXTENDED_DASD_IO);
        log(format!("locked + dismounted {label}"));
        held.push(h);
    }
    Ok(held)
}
