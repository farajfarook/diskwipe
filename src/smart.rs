//! SMART / health.
//! * ATA/SATA: legacy SMART IOCTLs, exactly the route HDDLLF uses (SMART_GET_VERSION 0x74080,
//!   SMART_RCV_DRIVE_DATA 0x7c088 with IDENTIFY 0xEC and SMART READ DATA 0xB0/0xD0, cyl 0x4F/0xC2).
//! * NVMe: IOCTL_STORAGE_QUERY_PROPERTY + StorageDeviceProtocolSpecificProperty
//!   (Identify Controller, Health Information log page 0x02) — the supported Windows route.
use crate::win::*;
use anyhow::{Context, Result, bail};

// ---------------- ATA ----------------

#[derive(Debug, Default, Clone)]
pub struct AtaIdentify {
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub lba48_sectors: u64,
    pub smart_supported: bool,
    pub smart_enabled: bool,
    pub security: AtaSecurity,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct AtaSecurity {
    pub supported: bool,
    pub enabled: bool,
    pub locked: bool,
    pub frozen: bool,
    pub count_expired: bool,
    pub enhanced_erase_supported: bool,
    /// minutes (word 89/90 * 2), 0 = not reported
    pub erase_minutes: u32,
    pub enhanced_erase_minutes: u32,
}

#[derive(Debug, Clone)]
pub struct SmartAttr {
    pub id: u8,
    pub name: &'static str,
    pub flags: u16,
    pub current: u8,
    pub worst: u8,
    pub threshold: Option<u8>,
    pub raw: u64,
}

fn ata_string(words: &[u16], from: usize, to: usize) -> String {
    let mut s = String::new();
    for w in &words[from..to] {
        s.push((w >> 8) as u8 as char);
        s.push((w & 0xff) as u8 as char);
    }
    s.trim().to_string()
}

fn smart_cmd(h: &Handle, drive: u8, feature: u8, cmd: u8, cyl: (u8, u8)) -> Result<Vec<u8>> {
    let inp = SENDCMDINPARAMS {
        cBufferSize: 512,
        bDriveNumber: drive,
        irDriveRegs: IDEREGS {
            bFeaturesReg: feature,
            bSectorCountReg: 1,
            bSectorNumberReg: 1,
            bCylLowReg: cyl.0,
            bCylHighReg: cyl.1,
            bDriveHeadReg: 0xA0 | ((drive & 1) << 4),
            bCommandReg: cmd,
            bReserved: 0,
        },
        ..Default::default()
    };
    let mut out = vec![0u8; SENDCMDOUT_HDR + 512];
    let n = ioctl(
        h,
        SMART_RCV_DRIVE_DATA,
        &as_bytes(&inp)[..std::mem::size_of::<SENDCMDINPARAMS>() - 1],
        &mut out,
    )
    .context("SMART_RCV_DRIVE_DATA")?;
    if n < SENDCMDOUT_HDR + 512 {
        bail!("short SMART reply ({n} bytes)");
    }
    Ok(out[SENDCMDOUT_HDR..SENDCMDOUT_HDR + 512].to_vec())
}

fn ata_drive_number(h: &Handle) -> Result<u8> {
    let mut out = [0u8; std::mem::size_of::<GETVERSIONINPARAMS>()];
    ioctl(h, SMART_GET_VERSION, &[], &mut out)
        .context("SMART_GET_VERSION (not an ATA/SATA SMART device?)")?;
    let v: GETVERSIONINPARAMS = read_pod(&out, 0);
    // bIDEDeviceMap bit per drive; on modern AHCI it is usually 1 => drive 0.
    let map = v.bIDEDeviceMap;
    Ok((0..8u8).find(|i| map & (1 << i) != 0).unwrap_or(0))
}

pub fn parse_identify(raw: &[u8]) -> AtaIdentify {
    let w: Vec<u16> = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let sec = w[128];
    AtaIdentify {
        serial: ata_string(&w, 10, 20),
        firmware: ata_string(&w, 23, 27),
        model: ata_string(&w, 27, 47),
        lba48_sectors: (w[100] as u64)
            | (w[101] as u64) << 16
            | (w[102] as u64) << 32
            | (w[103] as u64) << 48,
        smart_supported: w[82] & 1 != 0,
        smart_enabled: w[85] & 1 != 0,
        security: AtaSecurity {
            supported: sec & 0x0001 != 0,
            enabled: sec & 0x0002 != 0,
            locked: sec & 0x0004 != 0,
            frozen: sec & 0x0008 != 0,
            count_expired: sec & 0x0010 != 0,
            enhanced_erase_supported: sec & 0x0020 != 0,
            erase_minutes: (w[89] & 0xff) as u32 * 2,
            enhanced_erase_minutes: (w[90] & 0xff) as u32 * 2,
        },
    }
}

pub fn ata_identify(h: &Handle) -> Result<AtaIdentify> {
    let drive = ata_drive_number(h)?;
    let raw = smart_cmd(h, drive, 0, ATA_ID_CMD, (0, 0))?;
    Ok(parse_identify(&raw))
}

pub fn ata_smart(h: &Handle) -> Result<Vec<SmartAttr>> {
    let drive = ata_drive_number(h)?;
    let data = smart_cmd(
        h,
        drive,
        SMART_READ_DATA,
        SMART_CMD,
        (SMART_CYL_LOW, SMART_CYL_HI),
    )?;
    let thr = smart_cmd(
        h,
        drive,
        SMART_READ_THRESHOLDS,
        SMART_CMD,
        (SMART_CYL_LOW, SMART_CYL_HI),
    )
    .ok();
    let mut v = Vec::new();
    for i in 0..30 {
        let o = 2 + i * 12;
        let id = data[o];
        if id == 0 {
            continue;
        }
        let mut raw = [0u8; 8];
        raw[..6].copy_from_slice(&data[o + 5..o + 11]);
        let threshold = thr.as_ref().and_then(|t| {
            (0..30)
                .map(|j| 2 + j * 12)
                .find(|&p| t[p] == id)
                .map(|p| t[p + 1])
        });
        v.push(SmartAttr {
            id,
            name: attr_name(id),
            flags: u16::from_le_bytes([data[o + 1], data[o + 2]]),
            current: data[o + 3],
            worst: data[o + 4],
            threshold,
            raw: u64::from_le_bytes(raw),
        });
    }
    Ok(v)
}

pub fn attr_name(id: u8) -> &'static str {
    match id {
        1 => "Raw Read Error Rate",
        3 => "Spin Up Time",
        4 => "Start/Stop Count",
        5 => "Reallocated Sectors Count",
        7 => "Seek Error Rate",
        9 => "Power-On Hours",
        10 => "Spin Retry Count",
        12 => "Power Cycle Count",
        170 => "Available Reserved Space",
        171 => "Program Fail Count",
        172 => "Erase Fail Count",
        173 => "Wear Leveling Count",
        174 => "Unexpected Power Loss",
        177 => "Wear Range Delta",
        179 => "Used Reserved Block Count",
        181 => "Program Fail Count Total",
        182 => "Erase Fail Count Total",
        183 => "Runtime Bad Block",
        184 => "End-to-End Error",
        187 => "Reported Uncorrectable Errors",
        188 => "Command Timeout",
        190 => "Airflow Temperature",
        192 => "Power-off Retract Count",
        193 => "Load Cycle Count",
        194 => "Temperature",
        195 => "Hardware ECC Recovered",
        196 => "Reallocation Event Count",
        197 => "Current Pending Sector Count",
        198 => "Offline Uncorrectable",
        199 => "UDMA CRC Error Count",
        231 => "SSD Life Left",
        233 => "Media Wearout Indicator",
        241 => "Total LBAs Written",
        242 => "Total LBAs Read",
        _ => "Unknown",
    }
}

// ---------------- NVMe ----------------

#[derive(Debug, Default, Clone)]
pub struct NvmeIdentify {
    pub model: String,
    pub serial: String,
    pub firmware: String,
    /// OACS bit 1: Format NVM supported; SANICAP bits: crypto/block/overwrite sanitize
    pub format_supported: bool,
    pub sanitize_crypto: bool,
    pub sanitize_block: bool,
    pub sanitize_overwrite: bool,
    /// FNA bit 2: cryptographic erase supported as part of Format NVM
    pub format_crypto_erase: bool,
}

#[derive(Debug, Default, Clone)]
pub struct NvmeHealth {
    pub critical_warning: u8,
    pub temperature_c: i32,
    pub available_spare: u8,
    pub spare_threshold: u8,
    pub percentage_used: u8,
    pub data_units_read: u128,
    pub data_units_written: u128,
    pub power_cycles: u128,
    pub power_on_hours: u128,
    pub unsafe_shutdowns: u128,
    pub media_errors: u128,
    pub error_log_entries: u128,
}

fn nvme_query(h: &Handle, data_type: u32, value: u32, sub: u32, len: u32) -> Result<Vec<u8>> {
    let hdr = 8usize; // STORAGE_PROPERTY_QUERY: PropertyId + QueryType
    let psd = std::mem::size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>();
    let total = hdr + psd + len as usize;
    let mut buf = vec![0u8; total];
    let q = STORAGE_PROPERTY_QUERY_HDR {
        PropertyId: StorageDeviceProtocolSpecificProperty,
        QueryType: PropertyStandardQuery,
    };
    buf[..hdr].copy_from_slice(as_bytes(&q));
    let d = STORAGE_PROTOCOL_SPECIFIC_DATA {
        ProtocolType: ProtocolTypeNvme,
        DataType: data_type,
        ProtocolDataRequestValue: value,
        ProtocolDataRequestSubValue: sub,
        ProtocolDataOffset: psd as u32,
        ProtocolDataLength: len,
        ..Default::default()
    };
    buf[hdr..hdr + psd].copy_from_slice(as_bytes(&d));
    let inp = buf.clone();
    let n = ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, &inp, &mut buf)
        .context("IOCTL_STORAGE_QUERY_PROPERTY (NVMe)")?;
    // Output: STORAGE_PROTOCOL_DATA_DESCRIPTOR { Version, Size, ProtocolSpecificData } then data.
    let desc_hdr = 8;
    let rd: STORAGE_PROTOCOL_SPECIFIC_DATA = read_pod(&buf, desc_hdr);
    let off = desc_hdr + rd.ProtocolDataOffset as usize;
    let dlen = rd.ProtocolDataLength as usize;
    if off + dlen > n.max(buf.len()) || dlen == 0 {
        bail!("NVMe query returned no data");
    }
    Ok(buf[off..off + dlen].to_vec())
}

fn le128(b: &[u8]) -> u128 {
    let mut a = [0u8; 16];
    a.copy_from_slice(&b[..16]);
    u128::from_le_bytes(a)
}

pub fn nvme_identify(h: &Handle) -> Result<NvmeIdentify> {
    let d = nvme_query(
        h,
        NVMeDataTypeIdentify,
        NVME_IDENTIFY_CNS_CONTROLLER,
        0,
        4096,
    )?;
    let s = |a: usize, b: usize| String::from_utf8_lossy(&d[a..b]).trim().to_string();
    let oacs = u16::from_le_bytes([d[256], d[257]]);
    let fna = d[524];
    let sanicap = u32::from_le_bytes([d[328], d[329], d[330], d[331]]);
    Ok(NvmeIdentify {
        serial: s(4, 24),
        model: s(24, 64),
        firmware: s(64, 72),
        format_supported: oacs & 0x2 != 0,
        format_crypto_erase: fna & 0x4 != 0,
        sanitize_crypto: sanicap & 0x1 != 0,
        sanitize_block: sanicap & 0x2 != 0,
        sanitize_overwrite: sanicap & 0x4 != 0,
    })
}

pub fn nvme_health(h: &Handle) -> Result<NvmeHealth> {
    let d = nvme_query(h, NVMeDataTypeLogPage, NVME_LOG_PAGE_HEALTH_INFO, 0, 512)?;
    let kelvin = u16::from_le_bytes([d[1], d[2]]) as i32;
    Ok(NvmeHealth {
        critical_warning: d[0],
        temperature_c: if kelvin > 0 { kelvin - 273 } else { 0 },
        available_spare: d[3],
        spare_threshold: d[4],
        percentage_used: d[5],
        data_units_read: le128(&d[32..]),
        data_units_written: le128(&d[48..]),
        power_cycles: le128(&d[112..]),
        power_on_hours: le128(&d[128..]),
        unsafe_shutdowns: le128(&d[144..]),
        media_errors: le128(&d[160..]),
        error_log_entries: le128(&d[176..]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identify_parsing() {
        let mut w = [0u16; 256];
        let put = |w: &mut [u16; 256], at: usize, s: &str| {
            for (i, c) in s.as_bytes().chunks(2).enumerate() {
                w[at + i] = (c[0] as u16) << 8 | *c.get(1).unwrap_or(&b' ') as u16;
            }
        };
        put(&mut w, 10, "SN123456            ");
        put(&mut w, 27, "TEST SSD 1TB                            ");
        put(&mut w, 23, "FW01    ");
        w[82] = 1;
        w[85] = 1;
        w[100] = 0x5000;
        w[101] = 0x0001; // 0x15000 sectors
        w[128] = 0x0001 | 0x0008 | 0x0020; // supported, frozen, enhanced
        w[89] = 3;
        w[90] = 5;
        let raw: Vec<u8> = w.iter().flat_map(|x| x.to_le_bytes()).collect();
        let id = parse_identify(&raw);
        assert_eq!(id.serial, "SN123456");
        assert_eq!(id.model, "TEST SSD 1TB");
        assert_eq!(id.firmware, "FW01");
        assert_eq!(id.lba48_sectors, 0x15000);
        assert!(id.smart_supported && id.smart_enabled);
        assert!(
            id.security.supported && id.security.frozen && id.security.enhanced_erase_supported
        );
        assert!(!id.security.locked);
        assert_eq!(
            (
                id.security.erase_minutes,
                id.security.enhanced_erase_minutes
            ),
            (6, 10)
        );
    }
}
