//! Overwrite engine. Same shape as HDDLLF FUN_004f1c54 (zero buffer, SetFilePointerEx+WriteFile,
//! adaptive chunk up to 32 MiB, %/sector/MB/s, error classification) with fixes:
//! * quick mode wipes the START and the END (GPT backup header lives in the last 33 sectors);
//! * unbuffered + write-through I/O, sector-aligned chunks;
//! * optional read-back verification; Ctrl-C cancels cleanly.
use crate::win::*;
use anyhow::{Result, bail};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub static CANCEL: AtomicBool = AtomicBool::new(false);

const MIN_CHUNK: usize = 1 << 20; // 1 MiB
const MAX_CHUNK: usize = 32 << 20; // 32 MiB (same cap as HDDLLF's 0x2000000)

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Pattern {
    Zero,
    Ones,
    Random,
}

#[derive(Debug, Clone)]
pub struct Plan {
    /// (offset, length) ranges to overwrite, in bytes, sector aligned.
    pub ranges: Vec<(u64, u64)>,
    pub sector: u32,
    pub pattern: Pattern,
    pub verify: bool,
}

impl Plan {
    pub fn full(size: u64, sector: u32, pattern: Pattern, verify: bool) -> Self {
        let size = size - size % sector as u64;
        Self {
            ranges: vec![(0, size)],
            sector,
            pattern,
            verify,
        }
    }
    /// First and last `mib` MiB (MBR/GPT primary + GPT backup + most FS metadata at the start).
    pub fn quick(size: u64, sector: u32, mib: u64, pattern: Pattern, verify: bool) -> Self {
        let size = size - size % sector as u64;
        let n = (mib << 20).min(size);
        let n = n - n % sector as u64;
        let ranges = if n * 2 >= size {
            vec![(0, size)]
        } else {
            vec![(0, n), (size - n, n)]
        };
        Self {
            ranges,
            sector,
            pattern,
            verify,
        }
    }
    pub fn total(&self) -> u64 {
        self.ranges.iter().map(|r| r.1).sum()
    }
}

/// Anything we can seek/write/read raw: a physical disk handle or an image file.
pub trait Target {
    fn write_at(&mut self, off: u64, buf: &[u8]) -> std::io::Result<usize>;
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> std::io::Result<usize>;
    fn flush(&mut self) -> std::io::Result<()>;
}

pub struct HandleTarget(pub Handle);
impl HandleTarget {
    fn seek(&self, off: u64) -> std::io::Result<()> {
        if unsafe { SetFilePointerEx(self.0.0, off as i64, std::ptr::null_mut(), FILE_BEGIN) } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
}
impl Target for HandleTarget {
    fn write_at(&mut self, off: u64, buf: &[u8]) -> std::io::Result<usize> {
        self.seek(off)?;
        let mut n = 0u32;
        if unsafe {
            WriteFile(
                self.0.0,
                buf.as_ptr().cast(),
                buf.len() as u32,
                &mut n,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(n as usize)
    }
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        self.seek(off)?;
        let mut n = 0u32;
        if unsafe {
            ReadFile(
                self.0.0,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut n,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(n as usize)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if unsafe { FlushFileBuffers(self.0.0) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
}

/// HDDLLF's GetLastError switch: device gone => fatal; others => log and continue.
fn is_fatal(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(55) | Some(2) | Some(21) | Some(1167)) // DEV_NOT_EXIST, FILE_NOT_FOUND, NOT_READY, DEVICE_NOT_CONNECTED
}

fn describe(e: &std::io::Error) -> String {
    let hint = match e.raw_os_error() {
        Some(19) => " (write-protected)",
        Some(21) => " (device not ready)",
        Some(55) | Some(2) | Some(1167) => " (device removed)",
        Some(121) => " (timeout)",
        Some(1117) => " (I/O device error)",
        Some(5) => " (access denied — volume still mounted?)",
        _ => "",
    };
    format!("{e}{hint}")
}

struct Xorshift(u64);
impl Xorshift {
    fn fill(&mut self, b: &mut [u8]) {
        for c in b.chunks_mut(8) {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            let v = self.0.to_le_bytes();
            c.copy_from_slice(&v[..c.len()]);
        }
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub written: u64,
    pub bad_ranges: Vec<(u64, u64, String)>,
    pub verify_mismatches: u64,
    pub cancelled: bool,
    pub elapsed: Duration,
}

pub struct Progress<'a> {
    pub on_tick: &'a mut dyn FnMut(u64, u64, f64, u64), // done, total, MB/s, current offset
}

pub fn run(t: &mut dyn Target, plan: &Plan, prog: &mut Progress) -> Result<Report> {
    let sector = plan.sector as usize;
    let mut buf = AlignedBuf::new(MAX_CHUNK)?;
    match plan.pattern {
        Pattern::Zero => {} // VirtualAlloc memory is already zero
        Pattern::Ones => buf.as_mut_slice().fill(0xFF),
        Pattern::Random => {
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(1);
            Xorshift(0x9E37_79B9_7F4A_7C15 ^ seed | 1).fill(buf.as_mut_slice())
        }
    }
    let total = plan.total();
    let mut rep = Report::default();
    let start = Instant::now();
    let mut chunk = MIN_CHUNK;
    let mut last_tick = Instant::now() - Duration::from_secs(1);

    'outer: for &(roff, rlen) in &plan.ranges {
        let mut pos = 0u64;
        while pos < rlen {
            if CANCEL.load(Ordering::Relaxed) {
                rep.cancelled = true;
                break 'outer;
            }
            let n = (chunk as u64).min(rlen - pos) as usize;
            let n = n - n % sector;
            let off = roff + pos;
            let t0 = Instant::now();
            match t.write_at(off, &buf.as_slice()[..n]) {
                Ok(w) if w == n => {
                    rep.written += n as u64;
                    // grow while a chunk takes < 250 ms (HDDLLF: double while batch < 1000 ms)
                    if t0.elapsed() < Duration::from_millis(250) && chunk < MAX_CHUNK {
                        chunk *= 2;
                    }
                }
                Ok(w) => {
                    rep.bad_ranges
                        .push((off, n as u64, format!("short write {w}/{n}")));
                }
                Err(e) if is_fatal(&e) => bail!("write failed at offset {off}: {}", describe(&e)),
                Err(e) => {
                    rep.bad_ranges.push((off, n as u64, describe(&e)));
                    chunk = MIN_CHUNK;
                }
            }
            pos += n as u64;
            if last_tick.elapsed() >= Duration::from_millis(200) || pos >= rlen {
                let secs = start.elapsed().as_secs_f64().max(1e-3);
                (prog.on_tick)(rep.written, total, rep.written as f64 / secs / 1e6, off);
                last_tick = Instant::now();
            }
        }
    }
    let _ = t.flush();

    if plan.verify && !rep.cancelled {
        let mut rb = AlignedBuf::new(MAX_CHUNK)?;
        let mut done = 0u64;
        let vstart = Instant::now();
        eprintln!();
        eprint!("  verifying...");
        for &(roff, rlen) in &plan.ranges {
            let mut pos = 0u64;
            while pos < rlen {
                if CANCEL.load(Ordering::Relaxed) {
                    rep.cancelled = true;
                    break;
                }
                let n = (MAX_CHUNK as u64).min(rlen - pos) as usize;
                let n = n - n % sector;
                let off = roff + pos;
                match t.read_at(off, &mut rb.as_mut_slice()[..n]) {
                    Ok(r) if r == n => {
                        if rb.as_slice()[..n] != buf.as_slice()[..n] {
                            rep.verify_mismatches += 1;
                        }
                    }
                    Ok(_) | Err(_) => rep.verify_mismatches += 1,
                }
                pos += n as u64;
                done += n as u64;
                let secs = vstart.elapsed().as_secs_f64().max(1e-3);
                (prog.on_tick)(done, total, done as f64 / secs / 1e6, off);
            }
        }
    }
    rep.elapsed = start.elapsed();
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mem(Vec<u8>, usize /*fail at offset*/);
    impl Target for Mem {
        fn write_at(&mut self, off: u64, buf: &[u8]) -> std::io::Result<usize> {
            if self.1 != usize::MAX && (off as usize..off as usize + buf.len()).contains(&self.1) {
                return Err(std::io::Error::from_raw_os_error(1117));
            }
            self.0[off as usize..off as usize + buf.len()].copy_from_slice(buf);
            Ok(buf.len())
        }
        fn read_at(&mut self, off: u64, buf: &mut [u8]) -> std::io::Result<usize> {
            buf.copy_from_slice(&self.0[off as usize..off as usize + buf.len()]);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn run_on(mem: &mut Mem, plan: &Plan) -> Report {
        CANCEL.store(false, Ordering::SeqCst);
        let mut tick = |_, _, _, _| {};
        run(mem, plan, &mut Progress { on_tick: &mut tick }).unwrap()
    }

    #[test]
    fn quick_plan_covers_start_and_end() {
        let p = Plan::quick(1 << 30, 512, 10, Pattern::Zero, false);
        assert_eq!(
            p.ranges,
            vec![(0, 10 << 20), ((1 << 30) - (10 << 20), 10 << 20)]
        );
        // small disk: one range covering everything
        let p = Plan::quick(15 << 20, 512, 10, Pattern::Zero, false);
        assert_eq!(p.ranges, vec![(0, 15 << 20)]);
    }

    #[test]
    fn full_plan_is_sector_aligned() {
        let p = Plan::full(1_000_000_123, 4096, Pattern::Zero, false);
        assert_eq!(p.ranges[0].1 % 4096, 0);
        assert!(p.ranges[0].1 <= 1_000_000_123);
    }

    #[test]
    fn full_zero_wipe_with_verify() {
        let mut m = Mem(vec![0xAB; 70 << 20], usize::MAX);
        let plan = Plan::full(m.0.len() as u64, 512, Pattern::Zero, true);
        let r = run_on(&mut m, &plan);
        assert_eq!(r.written, 70 << 20);
        assert_eq!(r.verify_mismatches, 0);
        assert!(m.0.iter().all(|&b| b == 0));
    }

    #[test]
    fn quick_wipe_leaves_middle() {
        let mut m = Mem(vec![0xAB; 64 << 20], usize::MAX);
        let plan = Plan::quick(m.0.len() as u64, 512, 4, Pattern::Ones, false);
        run_on(&mut m, &plan);
        assert!(m.0[..4 << 20].iter().all(|&b| b == 0xFF));
        assert!(m.0[(60 << 20)..].iter().all(|&b| b == 0xFF));
        assert_eq!(m.0[32 << 20], 0xAB);
    }

    #[test]
    fn io_error_is_recorded_and_wipe_continues() {
        let mut m = Mem(vec![0xAB; 8 << 20], 3 << 20);
        let plan = Plan::full(m.0.len() as u64, 512, Pattern::Zero, false);
        let r = run_on(&mut m, &plan);
        assert_eq!(r.bad_ranges.len(), 1);
        assert_eq!(*m.0.last().unwrap(), 0); // kept going past the bad chunk
    }
}
