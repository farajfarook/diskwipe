//! Drive enumeration + identification (what HDDLLF does in FUN_004f08ec / FUN_004e92f0).
use crate::win::*;
use anyhow::{Context, Result};

pub const MAX_DISKS: u32 = 64;

#[derive(Debug, Clone, Default)]
pub struct DiskInfo {
    pub number: u32,
    pub path: String,
    pub vendor: String,
    pub model: String,
    pub revision: String,
    pub serial: String,
    pub bus: &'static str,
    pub bus_raw: u32,
    pub removable: bool,
    pub size_bytes: u64,
    pub sector_size: u32,
}

impl DiskInfo {
    pub fn sectors(&self) -> u64 {
        if self.sector_size == 0 {
            0
        } else {
            self.size_bytes / self.sector_size as u64
        }
    }
    pub fn display_name(&self) -> String {
        let s = format!("{} {}", self.vendor, self.model);
        s.trim().to_string()
    }
}

pub fn disk_path(n: u32) -> String {
    format!(r"\\.\PhysicalDrive{n}")
}

/// STORAGE_BUS_TYPE -> text (same table as HDDLLF FUN_004e8eac, plus newer types).
pub fn bus_name(t: u32) -> &'static str {
    match t {
        1 => "SCSI",
        2 => "ATAPI",
        3 => "ATA",
        4 => "IEEE 1394",
        5 => "SSA",
        6 => "FIBRE",
        7 => "USB",
        8 => "RAID",
        9 => "iSCSI",
        10 => "SAS",
        11 => "SATA",
        12 => "SD",
        13 => "MMC",
        14 => "VIRTUAL",
        15 => "FILE-BACKED VIRTUAL",
        16 => "SPACES",
        17 => "NVMe",
        18 => "SCM",
        19 => "UFS",
        20 => "NVMe-oF",
        _ => "UNKNOWN",
    }
}
pub const BUS_ATA: u32 = 3;
pub const BUS_SATA: u32 = 11;
pub const BUS_NVME: u32 = 17;

/// Open a disk for metadata queries only (no read/write access needed, works without admin).
pub fn open_query(n: u32) -> std::io::Result<Handle> {
    open(&disk_path(n), 0, 0)
}

fn c_string_at(buf: &[u8], off: u32) -> String {
    if off == 0 || off as usize >= buf.len() {
        return String::new();
    }
    let s = &buf[off as usize..];
    let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
    String::from_utf8_lossy(&s[..end]).trim().to_string()
}

pub fn query_descriptor(h: &Handle, info: &mut DiskInfo) -> Result<()> {
    let q = STORAGE_PROPERTY_QUERY_HDR {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
    };
    let mut inp = as_bytes(&q).to_vec();
    inp.push(0); // AdditionalParameters[1]
    inp.resize(12, 0);
    let mut out = vec![0u8; 4096];
    let n = ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, &inp, &mut out)
        .context("IOCTL_STORAGE_QUERY_PROPERTY")?;
    out.truncate(n);
    let d: STORAGE_DEVICE_DESCRIPTOR = read_pod(&out, 0);
    info.vendor = c_string_at(&out, d.VendorIdOffset);
    info.model = c_string_at(&out, d.ProductIdOffset);
    info.revision = c_string_at(&out, d.ProductRevisionOffset);
    info.serial = c_string_at(&out, d.SerialNumberOffset)
        .trim_end_matches('.')
        .to_string();
    info.bus_raw = d.BusType;
    info.bus = bus_name(d.BusType);
    info.removable = d.RemovableMedia != 0;
    Ok(())
}

pub fn query_size(h: &Handle, info: &mut DiskInfo) -> Result<()> {
    let mut g = [0u8; std::mem::size_of::<DISK_GEOMETRY>()];
    ioctl(h, IOCTL_DISK_GET_DRIVE_GEOMETRY, &[], &mut g)
        .context("IOCTL_DISK_GET_DRIVE_GEOMETRY")?;
    let geo: DISK_GEOMETRY = read_pod(&g, 0);
    info.sector_size = geo.BytesPerSector.max(512);
    let mut l = [0u8; 8];
    match ioctl(h, IOCTL_DISK_GET_LENGTH_INFO, &[], &mut l) {
        Ok(_) => info.size_bytes = u64::from_le_bytes(l),
        // GET_LENGTH_INFO needs FILE_READ_ACCESS; fall back to geometry when opened query-only.
        Err(_) => {
            info.size_bytes = geo.Cylinders as u64
                * geo.TracksPerCylinder as u64
                * geo.SectorsPerTrack as u64
                * geo.BytesPerSector as u64
        }
    }
    Ok(())
}

pub fn identify(n: u32) -> Result<DiskInfo> {
    let h = open_query(n).with_context(|| format!("open {}", disk_path(n)))?;
    let mut info = DiskInfo {
        number: n,
        path: disk_path(n),
        ..Default::default()
    };
    query_descriptor(&h, &mut info)?;
    // A read handle (if we have rights) gives the exact length; otherwise geometry estimate.
    if let Ok(rh) = open(&disk_path(n), GENERIC_READ, 0) {
        query_size(&rh, &mut info)?;
    } else {
        query_size(&h, &mut info)?;
    }
    Ok(info)
}

/// Enumerate \\.\PhysicalDrive0..63. Missing numbers are skipped (disks can be sparse).
pub fn list() -> Vec<Result<DiskInfo>> {
    let mut v = Vec::new();
    for n in 0..MAX_DISKS {
        match open_query(n) {
            Ok(_) => v.push(identify(n)),
            Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND) => continue,
            Err(e) => v.push(Err(anyhow::Error::new(e).context(disk_path(n)))),
        }
    }
    v
}

pub fn human(bytes: u64) -> String {
    const U: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut x = bytes as f64;
    let mut i = 0;
    while x >= 1000.0 && i < U.len() - 1 {
        x /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{x:.1} {}", U[i])
    }
}
