//! diskwipe — inspect and wipe physical disks on Windows.
//! Re-implementation of what HDD Low Level Format Tool 4.50 actually does (see HDDLLF-analysis.md),
//! plus firmware-level sanitize and strict safety rails.
#![cfg(windows)]

mod disk;
mod guard;
mod sanitize;
mod smart;
mod volumes;
mod win;
mod wipe;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use disk::{DiskInfo, human};
use std::io::Write;
use std::sync::atomic::Ordering;
use win::*;

#[derive(Parser)]
#[command(
    name = "diskwipe",
    version,
    about = "Inspect, overwrite and firmware-sanitize physical disks (Windows)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List physical disks (\\.\PhysicalDriveN)
    List,
    /// Identify one disk: model, serial, bus, size, partitions, volumes, safety assessment
    Info { disk: u32 },
    /// SMART attributes (ATA/SATA) or NVMe health log
    Smart { disk: u32 },
    /// Overwrite a disk (zero fill by default). Dry run unless --execute.
    Wipe {
        disk: u32,
        /// Pattern to write
        #[arg(long, value_enum, default_value_t = wipe::Pattern::Zero)]
        pattern: wipe::Pattern,
        /// Only wipe the first and last N MiB (partition tables, GPT backup, FS metadata)
        #[arg(long, value_name = "MIB", num_args = 0..=1, default_missing_value = "10")]
        quick: Option<u64>,
        /// Read everything back afterwards and compare
        #[arg(long)]
        verify: bool,
        #[command(flatten)]
        safety: Safety,
    },
    /// Firmware-level erase via IOCTL_STORAGE_REINITIALIZE_MEDIA (NVMe sanitize / device erase). Dry run unless --execute.
    Sanitize {
        disk: u32,
        #[arg(long, value_enum, default_value_t = sanitize::Method::Default)]
        method: sanitize::Method,
        /// Timeout the driver should allow, seconds
        #[arg(long, default_value_t = 3600)]
        timeout: u32,
        #[command(flatten)]
        safety: Safety,
    },
    /// Overwrite an image file (.img/.vhd raw) with the same engine — safe way to test
    WipeFile {
        path: std::path::PathBuf,
        #[arg(long, value_enum, default_value_t = wipe::Pattern::Zero)]
        pattern: wipe::Pattern,
        #[arg(long, value_name = "MIB", num_args = 0..=1, default_missing_value = "10")]
        quick: Option<u64>,
        #[arg(long)]
        verify: bool,
        #[arg(long, default_value_t = 512)]
        sector: u32,
    },
}

#[derive(clap::Args)]
struct Safety {
    /// Actually do it. Without this flag only the plan is printed.
    #[arg(long)]
    execute: bool,
    /// Serial number of the disk, to confirm the target non-interactively
    #[arg(long, value_name = "SERIAL")]
    confirm_serial: Option<String>,
    /// Allow a disk that has an EFI System / active MBR partition (still never the Windows disk)
    #[arg(long)]
    allow_esp: bool,
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn real_main() -> Result<()> {
    let cli = Cli::parse();
    ctrlc::set_handler(|| {
        if wipe::CANCEL.swap(true, Ordering::SeqCst) {
            std::process::exit(130);
        }
        eprintln!("\ncancelling after the current chunk... (Ctrl-C again to abort now)");
    })?;
    match cli.cmd {
        Cmd::List => cmd_list(),
        Cmd::Info { disk } => cmd_info(disk),
        Cmd::Smart { disk } => cmd_smart(disk),
        Cmd::Wipe {
            disk,
            pattern,
            quick,
            verify,
            safety,
        } => cmd_wipe(disk, pattern, quick, verify, safety),
        Cmd::Sanitize {
            disk,
            method,
            timeout,
            safety,
        } => cmd_sanitize(disk, method, timeout, safety),
        Cmd::WipeFile {
            path,
            pattern,
            quick,
            verify,
            sector,
        } => cmd_wipe_file(&path, pattern, quick, verify, sector),
    }
}

fn cmd_list() -> Result<()> {
    let win_disk = volumes::windows_disk();
    println!(
        "{:<4} {:<34} {:<8} {:>10} {:<22} Notes",
        "#", "Model", "Bus", "Size", "Serial"
    );
    for r in disk::list() {
        match r {
            Ok(d) => {
                let mut notes = Vec::new();
                if win_disk == Some(d.number) {
                    notes.push("WINDOWS");
                }
                if d.removable {
                    notes.push("removable");
                }
                println!(
                    "{:<4} {:<34} {:<8} {:>10} {:<22} {}",
                    d.number,
                    trunc(&d.display_name(), 34),
                    d.bus,
                    human(d.size_bytes),
                    trunc(&d.serial, 22),
                    notes.join(",")
                );
            }
            Err(e) => println!("  ! {e:#}"),
        }
    }
    Ok(())
}

fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n - 1).collect::<String>() + "…"
    }
}

fn print_info(d: &DiskInfo) {
    println!("Disk {}  ({})", d.number, d.path);
    println!("  Vendor/Model : {}", d.display_name());
    println!("  Revision     : {}", d.revision);
    println!("  Serial       : {}", d.serial);
    println!(
        "  Bus          : {}{}",
        d.bus,
        if d.removable { " (removable)" } else { "" }
    );
    println!(
        "  Size         : {} ({} bytes, {} sectors x {} B)",
        human(d.size_bytes),
        d.size_bytes,
        d.sectors(),
        d.sector_size
    );
}

fn cmd_info(n: u32) -> Result<()> {
    let d = disk::identify(n)?;
    print_info(&d);
    if let Ok(h) = disk::open_query(n) {
        match volumes::layout(&h) {
            Ok(l) => println!(
                "  Layout       : {}, {} partition(s){}{}",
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
            ),
            Err(e) => println!("  Layout       : unavailable ({e:#})"),
        }
    }
    for v in volumes::on_disk(n) {
        println!(
            "  Volume       : {}  {}",
            v.mount_points.join(", "),
            v.guid_path
        );
    }
    let f = guard::assess(&d, &guard::Overrides { allow_esp: false });
    println!(
        "  Wipe allowed : {}",
        if f.refusals.is_empty() {
            "yes (with --execute + serial confirmation, as admin)"
        } else {
            "NO"
        }
    );
    for r in &f.refusals {
        println!("    - refused: {r}");
    }
    let c = sanitize::capabilities(&d, sanitize::Method::Default);
    for l in c.lines {
        println!("  Erase caps   : {l}");
    }
    Ok(())
}

fn cmd_smart(n: u32) -> Result<()> {
    let d = disk::identify(n)?;
    println!(
        "Disk {}: {} [{}] serial {}",
        n,
        d.display_name(),
        d.bus,
        d.serial
    );
    if d.bus_raw == disk::BUS_NVME {
        let h = open(&d.path, GENERIC_READ, 0)
            .or_else(|_| disk::open_query(n))
            .context("open disk")?;
        let id = smart::nvme_identify(&h).context("NVMe Identify Controller")?;
        println!("  Model {}  FW {}  SN {}", id.model, id.firmware, id.serial);
        let hl = smart::nvme_health(&h).context("NVMe Health Information log")?;
        let mb = |u: u128| human((u * 512_000) as u64);
        println!(
            "  Critical warning     : 0x{:02x}{}",
            hl.critical_warning,
            if hl.critical_warning == 0 {
                " (none)"
            } else {
                " (!)"
            }
        );
        println!("  Temperature          : {} °C", hl.temperature_c);
        println!(
            "  Available spare      : {}% (threshold {}%)",
            hl.available_spare, hl.spare_threshold
        );
        println!("  Percentage used      : {}%", hl.percentage_used);
        println!(
            "  Data read / written  : {} / {}",
            mb(hl.data_units_read),
            mb(hl.data_units_written)
        );
        println!("  Power cycles         : {}", hl.power_cycles);
        println!("  Power-on hours       : {}", hl.power_on_hours);
        println!("  Unsafe shutdowns     : {}", hl.unsafe_shutdowns);
        println!("  Media/integrity errs : {}", hl.media_errors);
        println!("  Error log entries    : {}", hl.error_log_entries);
        return Ok(());
    }
    // ATA/SATA: SMART_RCV_DRIVE_DATA needs read+write access.
    let h = open(&d.path, GENERIC_READ | GENERIC_WRITE, 0)
        .context("open disk read/write (SMART needs admin)")?;
    let id = smart::ata_identify(&h).context("ATA IDENTIFY")?;
    println!(
        "  Model {}  FW {}  SN {}  LBA48 sectors {}",
        id.model, id.firmware, id.serial, id.lba48_sectors
    );
    println!(
        "  SMART supported {} enabled {}",
        id.smart_supported, id.smart_enabled
    );
    let attrs = smart::ata_smart(&h).context("SMART READ DATA")?;
    println!(
        "  {:>3} {:<30} {:>4} {:>5} {:>5} {:>5} {:>14}",
        "ID", "Attribute", "Type", "Cur", "Worst", "Thr", "Raw"
    );
    for a in attrs {
        let fail = a
            .threshold
            .map(|t| t > 0 && a.current <= t)
            .unwrap_or(false);
        println!(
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
    Ok(())
}

/// Shared pre-flight for destructive disk commands. Returns the identified disk.
fn preflight(n: u32, safety: &Safety, what: &str) -> Result<DiskInfo> {
    let d = disk::identify(n)?;
    print_info(&d);
    let f = guard::assess(
        &d,
        &guard::Overrides {
            allow_esp: safety.allow_esp,
        },
    );
    for w in &f.warnings {
        println!("  ! {w}");
    }
    if !f.refusals.is_empty() {
        for r in &f.refusals {
            println!("  x REFUSED: {r}");
        }
        bail!("{what} refused for disk {n}");
    }
    Ok(d)
}

fn progress_line(done: u64, total: u64, mbps: f64, off: u64, sector: u32) {
    let pct = if total == 0 {
        100.0
    } else {
        done as f64 * 100.0 / total as f64
    };
    eprint!(
        "\r  {:6.2}%  {} / {}  sector {}  {:.1} MB/s   ",
        pct,
        human(done),
        human(total),
        off / sector as u64,
        mbps
    );
    let _ = std::io::stderr().flush();
}

fn cmd_wipe(
    n: u32,
    pattern: wipe::Pattern,
    quick: Option<u64>,
    verify: bool,
    safety: Safety,
) -> Result<()> {
    let d = preflight(n, &safety, "wipe")?;
    let plan = match quick {
        Some(m) => wipe::Plan::quick(d.size_bytes, d.sector_size, m, pattern, verify),
        None => wipe::Plan::full(d.size_bytes, d.sector_size, pattern, verify),
    };
    println!(
        "\nPlan: write {:?} over {} in {} range(s){}:",
        pattern,
        human(plan.total()),
        plan.ranges.len(),
        if verify { ", then verify" } else { "" }
    );
    for (o, l) in &plan.ranges {
        println!(
            "  bytes {}..{}  (LBA {}..{})",
            o,
            o + l,
            o / d.sector_size as u64,
            (o + l) / d.sector_size as u64
        );
    }
    println!("  then: delete partition table, IOCTL_DISK_UPDATE_PROPERTIES");
    if !safety.execute {
        println!(
            "\nDRY RUN — nothing was written. Re-run with --execute (as administrator) to wipe."
        );
        return Ok(());
    }
    guard::require_admin()?;
    guard::confirm_serial(&d, safety.confirm_serial.as_deref())?;

    let mut log = |s: String| println!("  {s}");
    let _locks = volumes::lock_and_dismount(n, &mut log)?;
    let h = open(
        &d.path,
        GENERIC_READ | GENERIC_WRITE,
        FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH,
    )
    .context("open disk for writing")?;
    // Drop the partition table first so Windows does not remount anything mid-wipe.
    if let Err(e) = ioctl_none(&h, IOCTL_DISK_DELETE_DRIVE_LAYOUT) {
        println!("  (could not delete drive layout first: {e}; continuing)");
    }
    let sector = d.sector_size;
    let mut target = wipe::HandleTarget(h);
    let mut tick = |done, total, mbps, off| progress_line(done, total, mbps, off, sector);
    let rep = wipe::run(
        &mut target,
        &plan,
        &mut wipe::Progress { on_tick: &mut tick },
    )?;
    eprintln!();
    let _ = ioctl_none(&target.0, IOCTL_DISK_UPDATE_PROPERTIES);
    report(&rep, plan.total())?;
    println!(
        "Remember to initialise the disk and create new partitions (Disk Management / diskpart)."
    );
    Ok(())
}

fn report(rep: &wipe::Report, total: u64) -> Result<()> {
    let secs = rep.elapsed.as_secs_f64().max(1e-3);
    println!(
        "Written {} of {} in {:.1}s ({:.1} MB/s average)",
        human(rep.written),
        human(total),
        secs,
        rep.written as f64 / secs / 1e6
    );
    for (o, l, e) in &rep.bad_ranges {
        println!("  write error at offset {o} (+{l}): {e}");
    }
    if rep.cancelled {
        bail!("cancelled by user — the disk is PARTIALLY wiped");
    }
    if !rep.bad_ranges.is_empty() {
        bail!("{} range(s) could not be written", rep.bad_ranges.len());
    }
    if rep.verify_mismatches > 0 {
        bail!("verification failed in {} chunk(s)", rep.verify_mismatches);
    }
    println!("Done.");
    Ok(())
}

fn cmd_sanitize(n: u32, method: sanitize::Method, timeout: u32, safety: Safety) -> Result<()> {
    let d = preflight(n, &safety, "sanitize")?;
    let caps = sanitize::capabilities(&d, method);
    println!(
        "\nPlan: IOCTL_STORAGE_REINITIALIZE_MEDIA, method {:?}, timeout {}s",
        method, timeout
    );
    for l in &caps.lines {
        println!("  {l}");
    }
    for b in &caps.blockers {
        println!("  x {b}");
    }
    if !caps.blockers.is_empty() {
        bail!("sanitize not possible with these settings");
    }
    println!(
        "  Note: Windows offloads the erase to the device and gives no guarantee of the result;"
    );
    println!(
        "        a sample of sectors is read back afterwards. ATA Security Erase is not sent (blocked outside WinPE)."
    );
    if !safety.execute {
        println!("\nDRY RUN — nothing was sent. Re-run with --execute (as administrator).");
        return Ok(());
    }
    guard::require_admin()?;
    guard::confirm_serial(&d, safety.confirm_serial.as_deref())?;
    let mut log = |s: String| println!("  {s}");
    let _locks = volumes::lock_and_dismount(n, &mut log)?;
    let h = open(&d.path, GENERIC_READ | GENERIC_WRITE, 0).context("open disk read/write")?;
    println!("  sending sanitize… (the drive may take minutes; do not power off)");
    let t0 = std::time::Instant::now();
    sanitize::run(&h, &d, method, timeout)?;
    println!("  completed in {:.1}s", t0.elapsed().as_secs_f64());
    let _ = ioctl_none(&h, IOCTL_DISK_UPDATE_PROPERTIES);
    match sanitize::sample(&h, &d) {
        Ok(s) => println!("  read-back sample: {s}"),
        Err(e) => println!("  read-back sample unavailable: {e:#}"),
    }
    println!("Done. Initialise the disk and create new partitions.");
    Ok(())
}

fn cmd_wipe_file(
    path: &std::path::Path,
    pattern: wipe::Pattern,
    quick: Option<u64>,
    verify: bool,
    sector: u32,
) -> Result<()> {
    let p = path.to_string_lossy();
    let h = open(
        &p,
        GENERIC_READ | GENERIC_WRITE,
        FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH,
    )
    .with_context(|| format!("open {p}"))?;
    let mut size = 0i64;
    if unsafe { GetFileSizeEx(h.0, &mut size) } == 0 {
        return Err(std::io::Error::last_os_error()).context("GetFileSizeEx");
    }
    let size = size as u64;
    let plan = match quick {
        Some(m) => wipe::Plan::quick(size, sector, m, pattern, verify),
        None => wipe::Plan::full(size, sector, pattern, verify),
    };
    println!(
        "Wiping {} ({}), {} range(s), pattern {:?}{}",
        p,
        human(size),
        plan.ranges.len(),
        pattern,
        if verify { ", verify" } else { "" }
    );
    let mut t = wipe::HandleTarget(h);
    let mut tick = |done, total, mbps, off| progress_line(done, total, mbps, off, sector);
    let rep = wipe::run(&mut t, &plan, &mut wipe::Progress { on_tick: &mut tick })?;
    eprintln!();
    report(&rep, plan.total())
}
