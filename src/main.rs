//! diskwipe — inspect and wipe physical disks on Windows.
//! Re-implementation of what HDD Low Level Format Tool 4.50 actually does (see HDDLLF-analysis.md),
//! plus firmware-level sanitize and strict safety rails.
//!
//! `diskwipe` with no arguments (or `diskwipe gui`) opens the GUI; any other command runs the CLI.
#![cfg(windows)]

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use diskwipe::disk::{self, DiskInfo, human};
use diskwipe::ops::{self, WipeOpts};
use diskwipe::{guard, report, sanitize, volumes, win, wipe};
use std::io::Write;
use std::sync::atomic::Ordering;

#[derive(Parser)]
#[command(
    name = "diskwipe",
    version = env!("DISKWIPE_VERSION"),
    about = "Inspect, overwrite and firmware-sanitize physical disks (Windows). Run without arguments for the GUI."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Open the graphical interface (same as running with no arguments)
    Gui,
    /// List physical disks (\\.\PhysicalDriveN)
    List,
    /// Identify one disk: model, serial, bus, size, partitions, volumes, safety assessment
    Info { disk: u32 },
    /// SMART attributes (ATA/SATA) or NVMe health log
    Smart { disk: u32 },
    /// Overwrite a disk (zero fill by default). Dry run unless --execute.
    Wipe {
        disk: u32,
        #[command(flatten)]
        opts: WipeArgs,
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
        #[command(flatten)]
        opts: WipeArgs,
        #[arg(long, default_value_t = 512)]
        sector: u32,
    },
}

#[derive(clap::Args)]
struct WipeArgs {
    /// Pattern to write
    #[arg(long, value_enum, default_value_t = wipe::Pattern::Zero)]
    pattern: wipe::Pattern,
    /// Only wipe the first and last N MiB (partition tables, GPT backup, FS metadata)
    #[arg(long, value_name = "MIB", num_args = 0..=1, default_missing_value = "10")]
    quick: Option<u64>,
    /// Read everything back afterwards and compare
    #[arg(long)]
    verify: bool,
}
impl WipeArgs {
    fn opts(&self) -> WipeOpts {
        WipeOpts {
            pattern: self.pattern,
            quick: self.quick,
            verify: self.verify,
        }
    }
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
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() <= 1 || args[1].eq_ignore_ascii_case("gui") {
        launch_gui();
    }
    if let Err(e) = real_main() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn launch_gui() -> ! {
    // Double-clicked from Explorer: the console window belongs only to us -> hide it.
    // Started from a terminal: leave the terminal alone.
    let mut pids = [0u32; 4];
    if unsafe { win::GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) } <= 1 {
        unsafe { win::FreeConsole() };
    }
    let code = match diskwipe::gui::run() {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("diskwipe GUI failed to start: {e}");
            eprintln!("{msg}");
            1
        }
    };
    std::process::exit(code)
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
        Cmd::Gui => launch_gui(),
        Cmd::List => cmd_list(),
        Cmd::Info { disk } => cmd_info(disk),
        Cmd::Smart { disk } => {
            println!("{}", report::smart_text(&disk::identify(disk)?)?);
            Ok(())
        }
        Cmd::Wipe { disk, opts, safety } => cmd_wipe(disk, opts.opts(), safety),
        Cmd::Sanitize {
            disk,
            method,
            timeout,
            safety,
        } => cmd_sanitize(disk, method, timeout, safety),
        Cmd::WipeFile { path, opts, sector } => cmd_wipe_file(&path, opts.opts(), sector),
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

fn cmd_info(n: u32) -> Result<()> {
    let d = disk::identify(n)?;
    println!("{}", report::details(&d));
    println!(
        "{}",
        report::verdict(&guard::assess(&d, &guard::Overrides { allow_esp: false }))
    );
    for l in report::caps(&d) {
        println!("  Erase caps   : {l}");
    }
    Ok(())
}

/// Shared pre-flight for destructive disk commands. Returns the identified disk.
fn preflight(n: u32, safety: &Safety, what: &str) -> Result<DiskInfo> {
    let d = disk::identify(n)?;
    println!("{}", report::header(&d));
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

/// Prompts for the serial when not given, then runs the same final gate as the GUI.
fn final_gate(d: &DiskInfo, safety: &Safety) -> Result<()> {
    guard::require_admin()?;
    let typed = match &safety.confirm_serial {
        Some(s) => s.clone(),
        None => {
            eprintln!(
                "\nType the serial number of disk {} ({}) to confirm: ",
                d.number,
                d.display_name()
            );
            let mut s = String::new();
            std::io::stdin().read_line(&mut s)?;
            s
        }
    };
    guard::check_destructive(
        d,
        &guard::Overrides {
            allow_esp: safety.allow_esp,
        },
        &typed,
    )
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

fn finish(rep: &wipe::Report, total: u64) -> Result<()> {
    eprintln!();
    let (lines, verdict) = ops::summarize(rep, total);
    for l in lines {
        println!("{l}");
    }
    verdict?;
    println!("Done.");
    Ok(())
}

fn cmd_wipe(n: u32, o: WipeOpts, safety: Safety) -> Result<()> {
    let d = preflight(n, &safety, "wipe")?;
    let plan = ops::plan_wipe(d.size_bytes, d.sector_size, &o);
    println!("\n{}", ops::plan_text(&plan, d.sector_size));
    if !safety.execute {
        println!(
            "\nDRY RUN — nothing was written. Re-run with --execute (as administrator) to wipe."
        );
        return Ok(());
    }
    final_gate(&d, &safety)?;
    let sector = d.sector_size;
    let rep = ops::wipe_disk(&d, &plan, &mut |s| println!("  {s}"), &mut |a, b, c, e| {
        progress_line(a, b, c, e, sector)
    })?;
    finish(&rep, plan.total())?;
    println!(
        "Remember to initialise the disk and create new partitions (Disk Management / diskpart)."
    );
    Ok(())
}

fn cmd_sanitize(n: u32, method: sanitize::Method, timeout: u32, safety: Safety) -> Result<()> {
    let d = preflight(n, &safety, "sanitize")?;
    let caps = sanitize::capabilities(&d, method);
    println!("\nPlan: IOCTL_STORAGE_REINITIALIZE_MEDIA, method {method:?}, timeout {timeout}s");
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
    final_gate(&d, &safety)?;
    let sample = ops::sanitize_disk(&d, method, timeout, &mut |s| println!("  {s}"))?;
    println!("  read-back sample: {sample}");
    println!("Done. Initialise the disk and create new partitions.");
    Ok(())
}

fn cmd_wipe_file(path: &std::path::Path, o: WipeOpts, sector: u32) -> Result<()> {
    let (plan, rep) = ops::wipe_file(
        &path.to_string_lossy(),
        &o,
        sector,
        &mut |s| println!("{s}"),
        &mut |a, b, c, e| progress_line(a, b, c, e, sector),
    )?;
    finish(&rep, plan.total())
}
