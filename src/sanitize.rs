//! Firmware-level erase ("real secure erase"), which HDDLLF does not do.
//!
//! Route: IOCTL_STORAGE_REINITIALIZE_MEDIA (Windows 10 1607+). Windows offloads the erase to the
//! device; for NVMe the method (crypto / block erase) can be chosen (Win10 21H1+/Server 2022).
//! Microsoft: limited to data disks on desktop SKUs (boot disks only under WinPE), and "there is
//! no guarantee as to the successful deletion or recoverability of the data".
//!
//! ATA SECURITY ERASE UNIT via IOCTL_ATA_PASS_THROUGH is deliberately NOT sent: since Windows 8 the
//! inbox ATA stack only allows Security Group commands under WinPE with a Microsoft hard-coded
//! password, and BIOSes normally freeze the drive. We read and report the ATA security state so the
//! user knows whether a WinPE / vendor-tool erase is even possible.
use crate::disk::{BUS_ATA, BUS_NVME, BUS_SATA, DiskInfo};
use crate::smart;
use crate::win::*;
use anyhow::{Context, Result, bail};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Method {
    /// Let the device/driver choose (default)
    Default,
    /// NVMe Sanitize - Crypto Erase (destroys the media encryption key)
    Crypto,
    /// NVMe Sanitize - Block Erase (erases all blocks)
    Block,
}

#[derive(Debug, Default)]
pub struct Capabilities {
    pub lines: Vec<String>,
    pub blockers: Vec<String>,
}

pub fn capabilities(info: &DiskInfo, method: Method) -> Capabilities {
    let mut c = Capabilities::default();
    match info.bus_raw {
        BUS_NVME => match open(&info.path, 0, 0).ok().and_then(|h| smart::nvme_identify(&h).ok()) {
            Some(id) => {
                c.lines.push(format!(
                    "NVMe: Format NVM {}, crypto-erase-on-format {}, Sanitize crypto {}, block {}, overwrite {}",
                    yn(id.format_supported), yn(id.format_crypto_erase), yn(id.sanitize_crypto), yn(id.sanitize_block), yn(id.sanitize_overwrite)
                ));
                if method == Method::Crypto && !id.sanitize_crypto {
                    c.blockers.push("drive does not report Sanitize Crypto Erase (SANICAP bit 0)".into());
                }
                if method == Method::Block && !id.sanitize_block {
                    c.blockers.push("drive does not report Sanitize Block Erase (SANICAP bit 1)".into());
                }
            }
            None => c.lines.push("NVMe identify unavailable (needs admin?); the driver will decide".into()),
        },
        BUS_ATA | BUS_SATA => {
            if method != Method::Default {
                c.blockers.push("--method crypto/block only applies to NVMe; use --method default for SATA".into());
            }
            match open(&info.path, GENERIC_READ | GENERIC_WRITE, 0).ok().and_then(|h| smart::ata_identify(&h).ok()) {
                Some(id) => {
                    let s = id.security;
                    c.lines.push(format!(
                        "ATA security: supported {}, enabled {}, locked {}, frozen {}, attempts exhausted {}, enhanced erase {} (est. {} / {} min)",
                        yn(s.supported), yn(s.enabled), yn(s.locked), yn(s.frozen), yn(s.count_expired), yn(s.enhanced_erase_supported), s.erase_minutes, s.enhanced_erase_minutes
                    ));
                    c.lines.push(if crate::guard::is_winpe() {
                        "running under WinPE: a vendor/WinPE ATA Security Erase is possible if the drive is not frozen".into()
                    } else {
                        "not WinPE: Windows blocks ATA Security Erase here; using the device-erase IOCTL instead".into()
                    });
                    if s.locked {
                        c.blockers.push("drive is ATA-security LOCKED (needs its user/master password first)".into());
                    }
                    if s.frozen {
                        c.lines.push("drive is FROZEN by the BIOS: ATA Security Erase is impossible until a sleep/resume or hot-plug; the Windows reinitialize-media request may still be refused".into());
                    }
                }
                None => c.lines.push("ATA IDENTIFY unavailable (USB bridge, RAID, or not admin)".into()),
            }
        }
        _ => c.lines.push(format!("bus {}: firmware erase support depends on the driver; Windows will refuse if unsupported", info.bus)),
    }
    c
}

fn yn(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

pub fn run(disk: &Handle, info: &DiskInfo, method: Method, timeout_s: u32) -> Result<()> {
    let mut p = STORAGE_REINITIALIZE_MEDIA {
        Version: std::mem::size_of::<STORAGE_REINITIALIZE_MEDIA>() as u32,
        Size: std::mem::size_of::<STORAGE_REINITIALIZE_MEDIA>() as u32,
        TimeoutInSeconds: timeout_s,
        SanitizeOption: 0,
    };
    p.SanitizeOption = match method {
        Method::Default => StorageSanitizeMethodDefault,
        Method::Block => StorageSanitizeMethodBlockErase,
        Method::Crypto => StorageSanitizeMethodCryptoErase,
    };
    let r = if method == Method::Default && info.bus_raw != BUS_NVME {
        // Older OSes require a NULL input buffer; non-NVMe ignores SanitizeOption anyway.
        ioctl(disk, IOCTL_STORAGE_REINITIALIZE_MEDIA, &[], &mut [])
    } else {
        ioctl(
            disk,
            IOCTL_STORAGE_REINITIALIZE_MEDIA,
            as_bytes(&p),
            &mut [],
        )
    };
    match r {
        Ok(_) => Ok(()),
        Err(e) => {
            let why = match e.raw_os_error() {
                Some(ERROR_INVALID_FUNCTION) | Some(ERROR_NOT_SUPPORTED) => {
                    " — the driver/device does not support firmware erase (USB bridge, RAID, or old OS)"
                }
                Some(ERROR_ACCESS_DENIED) => {
                    " — refused: Windows only allows this on data disks (boot disks need WinPE)"
                }
                Some(ERROR_BAD_COMMAND) => {
                    " — device rejected the command (frozen/locked ATA drive?)"
                }
                _ => "",
            };
            Err(e).context(format!("IOCTL_STORAGE_REINITIALIZE_MEDIA failed{why}"))
        }
    }
}

/// Post-erase spot check: read a few sectors and report what they contain.
pub fn sample(disk: &Handle, info: &DiskInfo) -> Result<String> {
    use crate::wipe::{HandleTarget, Target};
    let ss = info.sector_size as u64;
    let size = info.size_bytes - info.size_bytes % ss;
    if size < ss * 4 {
        bail!("disk too small to sample");
    }
    let offs = [
        0,
        ss * 34,
        size / 2 - (size / 2) % ss,
        size - ss * 33,
        size - ss,
    ];
    let mut buf = AlignedBuf::new(ss as usize)?;
    let mut t = HandleTarget(Handle(disk.0));
    let mut out = Vec::new();
    for o in offs {
        let kind = match t.read_at(o, buf.as_mut_slice()) {
            Ok(_) if buf.as_slice().iter().all(|&b| b == 0) => "zeros",
            Ok(_) if buf.as_slice().iter().all(|&b| b == 0xFF) => "0xFF",
            Ok(_) => "data",
            Err(_) => "unreadable",
        };
        out.push(format!("LBA {}: {kind}", o / ss));
    }
    std::mem::forget(t); // borrowed handle; the caller owns and closes it
    Ok(out.join(", "))
}
