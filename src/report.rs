//! Text reports shared by the CLI (printed) and the GUI (shown in panels).
use crate::disk::{self, DiskInfo, human};
use crate::win::*;
use crate::{guard, sanitize, smart, volumes};
use anyhow::{Context, Result};
use std::fmt::Write;

pub fn header(d: &DiskInfo) -> String {
    format!(
        "Disk {}  ({})\n  Vendor/Model : {}\n  Revision     : {}\n  Serial       : {}\n  Bus          : {}{}\n  Size         : {} ({} bytes, {} sectors x {} B)",
        d.number,
        d.path,
        d.display_name(),
        d.revision,
        d.serial,
        d.bus,
        if d.removable { " (removable)" } else { "" },
        human(d.size_bytes),
        d.size_bytes,
        d.sectors(),
        d.sector_size
    )
}

/// Header + layout + volumes (no verdict — callers add the one matching their overrides).
pub fn details(d: &DiskInfo) -> String {
    let mut s = header(d);
    if let Ok(h) = disk::open_query(d.number) {
        match volumes::layout(&h) {
            Ok(l) => {
                let _ = write!(
                    s,
                    "\n  Layout       : {}, {} partition(s){}{}",
                    l.style,
                    l.partitions,
                    if l.has_esp {
                        ", EFI System Partition"
                    } else {
                        ""
                    },
                    if l.has_active_mbr {
                        ", active MBR partition"
                    } else {
                        ""
                    }
                );
            }
            Err(e) => {
                let _ = write!(s, "\n  Layout       : unavailable ({e:#})");
            }
        }
    }
    for v in volumes::on_disk(d.number) {
        let _ = write!(
            s,
            "\n  Volume       : {}  {}",
            v.mount_points.join(", "),
            v.guid_path
        );
    }
    s
}

pub fn caps(d: &DiskInfo) -> Vec<String> {
    sanitize::capabilities(d, sanitize::Method::Default).lines
}

pub fn smart_text(d: &DiskInfo) -> Result<String> {
    let mut s = format!(
        "Disk {}: {} [{}] serial {}\n",
        d.number,
        d.display_name(),
        d.bus,
        d.serial
    );
    if d.bus_raw == disk::BUS_NVME {
        let h = open(&d.path, GENERIC_READ, 0)
            .or_else(|_| disk::open_query(d.number))
            .context("open disk")?;
        let id = smart::nvme_identify(&h).context("NVMe Identify Controller")?;
        let _ = writeln!(s, "  Firmware             : {}", id.firmware);
        let hl = smart::nvme_health(&h).context("NVMe Health Information log")?;
        let mb = |u: u128| human((u * 512_000) as u64);
        let _ = writeln!(
            s,
            "  Critical warning     : 0x{:02x}{}",
            hl.critical_warning,
            if hl.critical_warning == 0 {
                " (none)"
            } else {
                " (!)"
            }
        );
        let _ = writeln!(s, "  Temperature          : {} °C", hl.temperature_c);
        let _ = writeln!(
            s,
            "  Available spare      : {}% (threshold {}%)",
            hl.available_spare, hl.spare_threshold
        );
        let _ = writeln!(s, "  Percentage used      : {}%", hl.percentage_used);
        let _ = writeln!(
            s,
            "  Data read / written  : {} / {}",
            mb(hl.data_units_read),
            mb(hl.data_units_written)
        );
        let _ = writeln!(s, "  Power cycles         : {}", hl.power_cycles);
        let _ = writeln!(s, "  Power-on hours       : {}", hl.power_on_hours);
        let _ = writeln!(s, "  Unsafe shutdowns     : {}", hl.unsafe_shutdowns);
        let _ = writeln!(s, "  Media/integrity errs : {}", hl.media_errors);
        let _ = write!(s, "  Error log entries    : {}", hl.error_log_entries);
        return Ok(s);
    }
    // ATA/SATA: SMART_RCV_DRIVE_DATA needs read+write access.
    let h = open(&d.path, GENERIC_READ | GENERIC_WRITE, 0)
        .context("open disk read/write (SMART needs admin)")?;
    let id = smart::ata_identify(&h).context("ATA IDENTIFY")?;
    let _ = writeln!(s, "  Firmware             : {}", id.firmware);
    let _ = writeln!(s, "  LBA48 sectors        : {}", id.lba48_sectors);
    let _ = writeln!(
        s,
        "  SMART                : supported {}, enabled {}",
        id.smart_supported, id.smart_enabled
    );
    let attrs = smart::ata_smart(&h).context("SMART READ DATA")?;
    let _ = writeln!(
        s,
        "  {:>3} {:<30} {:>4} {:>5} {:>5} {:>5} {:>14}",
        "ID", "Attribute", "Type", "Cur", "Worst", "Thr", "Raw"
    );
    for a in attrs {
        let fail = a
            .threshold
            .map(|t| t > 0 && a.current <= t)
            .unwrap_or(false);
        let _ = writeln!(
            s,
            "  {:>3} {:<30} {:>4} {:>5} {:>5} {:>5} {:>14}{}",
            a.id,
            a.name,
            if a.flags & 1 != 0 { "Pre" } else { "Old" },
            a.current,
            a.worst,
            a.threshold
                .map(|t| t.to_string())
                .unwrap_or_else(|| "-".into()),
            a.raw,
            if fail { "  FAILING" } else { "" }
        );
    }
    Ok(s.trim_end().to_string())
}

pub fn verdict(f: &guard::Findings) -> String {
    let mut s = format!(
        "  Wipe allowed : {}",
        if f.refusals.is_empty() {
            "yes (needs serial confirmation, as admin)"
        } else {
            "NO"
        }
    );
    for r in &f.refusals {
        let _ = write!(s, "\n    - refused: {r}");
    }
    s
}
