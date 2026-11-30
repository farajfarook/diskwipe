//! Destructive operations shared by the CLI and the GUI. Callers must have passed
//! `guard::check_destructive` first; these functions only do the work.
use crate::disk::{DiskInfo, human};
use crate::win::*;
use crate::{sanitize, volumes, wipe};
use anyhow::{Context, Result, bail};
use std::sync::atomic::Ordering;

pub type Log<'a> = &'a mut dyn FnMut(String);
/// done bytes, total bytes, MB/s, current byte offset
pub type Tick<'a> = &'a mut dyn FnMut(u64, u64, f64, u64);

#[derive(Debug, Clone, Copy)]
pub struct WipeOpts {
    pub pattern: wipe::Pattern,
    /// Some(MiB) = quick wipe of first and last MiB
    pub quick: Option<u64>,
    pub verify: bool,
}

pub fn plan_wipe(size: u64, sector: u32, o: &WipeOpts) -> wipe::Plan {
    match o.quick {
        Some(m) => wipe::Plan::quick(size, sector, m, o.pattern, o.verify),
        None => wipe::Plan::full(size, sector, o.pattern, o.verify),
    }
}

pub fn plan_text(plan: &wipe::Plan, sector: u32) -> String {
    let mut s = format!(
        "Plan: write {:?} over {} in {} range(s){}:\n",
        plan.pattern,
        human(plan.total()),
        plan.ranges.len(),
        if plan.verify { ", then verify" } else { "" }
    );
    for (o, l) in &plan.ranges {
        s += &format!(
            "  bytes {}..{}  (LBA {}..{})\n",
            o,
            o + l,
            o / sector as u64,
            (o + l) / sector as u64
        );
    }
    s += "  then: delete partition table, IOCTL_DISK_UPDATE_PROPERTIES";
    s
}

pub fn wipe_disk(d: &DiskInfo, plan: &wipe::Plan, log: Log, tick: Tick) -> Result<wipe::Report> {
    wipe::CANCEL.store(false, Ordering::SeqCst);
    let _locks = volumes::lock_and_dismount(d.number, &mut *log)?;
    let h = open(
        &d.path,
        GENERIC_READ | GENERIC_WRITE,
        FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH,
    )
    .context("open disk for writing")?;
    // Drop the partition table first so Windows does not remount anything mid-wipe.
    if let Err(e) = ioctl_none(&h, IOCTL_DISK_DELETE_DRIVE_LAYOUT) {
        log(format!(
            "could not delete drive layout first: {e}; continuing"
        ));
    }
    log(format!("writing {}...", human(plan.total())));
    let mut target = wipe::HandleTarget(h);
    let rep = wipe::run(&mut target, plan, &mut wipe::Progress { on_tick: tick })?;
    let _ = ioctl_none(&target.0, IOCTL_DISK_UPDATE_PROPERTIES);
    Ok(rep)
}

pub fn wipe_file(
    path: &str,
    o: &WipeOpts,
    sector: u32,
    log: Log,
    tick: Tick,
) -> Result<(wipe::Plan, wipe::Report)> {
    wipe::CANCEL.store(false, Ordering::SeqCst);
    let h = open(
        path,
        GENERIC_READ | GENERIC_WRITE,
        FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH,
    )
    .with_context(|| format!("open {path}"))?;
    let mut size = 0i64;
    if unsafe { GetFileSizeEx(h.0, &mut size) } == 0 {
        return Err(std::io::Error::last_os_error()).context("GetFileSizeEx");
    }
    let plan = plan_wipe(size as u64, sector, o);
    log(format!(
        "Wiping {} ({}), {} range(s), pattern {:?}{}",
        path,
        human(size as u64),
        plan.ranges.len(),
        o.pattern,
        if o.verify { ", verify" } else { "" }
    ));
    let mut t = wipe::HandleTarget(h);
    let rep = wipe::run(&mut t, &plan, &mut wipe::Progress { on_tick: tick })?;
    Ok((plan, rep))
}

/// Returns the read-back sample text.
pub fn sanitize_disk(
    d: &DiskInfo,
    method: sanitize::Method,
    timeout: u32,
    log: Log,
) -> Result<String> {
    let _locks = volumes::lock_and_dismount(d.number, &mut *log)?;
    let h = open(&d.path, GENERIC_READ | GENERIC_WRITE, 0).context("open disk read/write")?;
    log("sending sanitize... (the drive may take minutes; do not power off)".into());
    let t0 = std::time::Instant::now();
    sanitize::run(&h, d, method, timeout)?;
    log(format!("completed in {:.1}s", t0.elapsed().as_secs_f64()));
    let _ = ioctl_none(&h, IOCTL_DISK_UPDATE_PROPERTIES);
    Ok(match sanitize::sample(&h, d) {
        Ok(s) => s,
        Err(e) => format!("unavailable: {e:#}"),
    })
}

/// Human summary lines + overall verdict.
pub fn summarize(rep: &wipe::Report, total: u64) -> (Vec<String>, Result<()>) {
    let secs = rep.elapsed.as_secs_f64().max(1e-3);
    let mut lines = vec![format!(
        "Written {} of {} in {:.1}s ({:.1} MB/s average)",
        human(rep.written),
        human(total),
        secs,
        rep.written as f64 / secs / 1e6
    )];
    for (o, l, e) in &rep.bad_ranges {
        lines.push(format!("write error at offset {o} (+{l}): {e}"));
    }
    let verdict = (|| {
        if rep.cancelled {
            bail!("cancelled by user — the disk is PARTIALLY wiped");
        }
        if !rep.bad_ranges.is_empty() {
            bail!("{} range(s) could not be written", rep.bad_ranges.len());
        }
        if rep.verify_mismatches > 0 {
            bail!("verification failed in {} chunk(s)", rep.verify_mismatches);
        }
        Ok(())
    })();
    (lines, verdict)
}
