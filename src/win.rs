//! Minimal hand-declared Win32 surface. Kept small on purpose so every struct layout
//! and IOCTL code used by the tool is visible in one place.
// Names mirror the Windows SDK (winioctl.h) so they can be grepped against it.
#![allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    clippy::upper_case_acronyms
)]

use std::ffi::c_void;
use std::io;

pub type HANDLE = *mut c_void;
pub type BOOL = i32;
pub const INVALID_HANDLE_VALUE: HANDLE = -1isize as HANDLE;

pub const GENERIC_READ: u32 = 0x8000_0000;
pub const GENERIC_WRITE: u32 = 0x4000_0000;
pub const FILE_SHARE_READ: u32 = 1;
pub const FILE_SHARE_WRITE: u32 = 2;
pub const OPEN_EXISTING: u32 = 3;
pub const OPEN_ALWAYS: u32 = 4;
pub const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
pub const FILE_FLAG_WRITE_THROUGH: u32 = 0x8000_0000;
pub const FILE_BEGIN: u32 = 0;

pub const MEM_COMMIT: u32 = 0x1000;
pub const MEM_RESERVE: u32 = 0x2000;
pub const MEM_RELEASE: u32 = 0x8000;
pub const PAGE_READWRITE: u32 = 0x04;

// ---- IOCTL / FSCTL codes (same ones HDDLLF uses, plus the erase/sanitize ones) ----
pub const IOCTL_DISK_GET_DRIVE_GEOMETRY: u32 = 0x0007_0000;
pub const IOCTL_DISK_GET_LENGTH_INFO: u32 = 0x0007_405C;
pub const IOCTL_DISK_GET_DRIVE_LAYOUT_EX: u32 = 0x0007_0050;
pub const IOCTL_DISK_DELETE_DRIVE_LAYOUT: u32 = 0x0007_C100;
pub const IOCTL_DISK_UPDATE_PROPERTIES: u32 = 0x0007_0140;
pub const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
pub const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
pub const IOCTL_STORAGE_REINITIALIZE_MEDIA: u32 = 0x002D_9640;
pub const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
pub const SMART_GET_VERSION: u32 = 0x0007_4080;
pub const SMART_RCV_DRIVE_DATA: u32 = 0x0007_C088;
pub const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
pub const FSCTL_UNLOCK_VOLUME: u32 = 0x0009_001C;
pub const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;
pub const FSCTL_ALLOW_EXTENDED_DASD_IO: u32 = 0x0009_0083;

pub const ERROR_FILE_NOT_FOUND: i32 = 2;
pub const ERROR_ACCESS_DENIED: i32 = 5;
pub const ERROR_INVALID_FUNCTION: i32 = 1;
pub const ERROR_NOT_SUPPORTED: i32 = 50;
pub const ERROR_BAD_COMMAND: i32 = 22;
pub const ERROR_DEV_NOT_EXIST: i32 = 55;
pub const ERROR_NO_MORE_FILES: i32 = 18;

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct DISK_GEOMETRY {
    pub Cylinders: i64,
    pub MediaType: u32,
    pub TracksPerCylinder: u32,
    pub SectorsPerTrack: u32,
    pub BytesPerSector: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct STORAGE_DEVICE_NUMBER {
    pub DeviceType: u32,
    pub DeviceNumber: u32,
    pub PartitionNumber: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct STORAGE_PROPERTY_QUERY_HDR {
    pub PropertyId: u32,
    pub QueryType: u32,
}
pub const StorageDeviceProperty: u32 = 0;
pub const StorageAdapterProperty: u32 = 1;
pub const StorageDeviceProtocolSpecificProperty: u32 = 50;
pub const PropertyStandardQuery: u32 = 0;

/// STORAGE_DEVICE_DESCRIPTOR header (variable-length strings follow at the offsets).
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct STORAGE_DEVICE_DESCRIPTOR {
    pub Version: u32,
    pub Size: u32,
    pub DeviceType: u8,
    pub DeviceTypeModifier: u8,
    pub RemovableMedia: u8,
    pub CommandQueueing: u8,
    pub VendorIdOffset: u32,
    pub ProductIdOffset: u32,
    pub ProductRevisionOffset: u32,
    pub SerialNumberOffset: u32,
    pub BusType: u32,
    pub RawPropertiesLength: u32,
}

/// STORAGE_PROTOCOL_SPECIFIC_DATA (used for NVMe identify / log pages).
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct STORAGE_PROTOCOL_SPECIFIC_DATA {
    pub ProtocolType: u32,
    pub DataType: u32,
    pub ProtocolDataRequestValue: u32,
    pub ProtocolDataRequestSubValue: u32,
    pub ProtocolDataOffset: u32,
    pub ProtocolDataLength: u32,
    pub FixedProtocolReturnData: u32,
    pub ProtocolDataRequestSubValue2: u32,
    pub ProtocolDataRequestSubValue3: u32,
    pub ProtocolDataRequestSubValue4: u32,
}
pub const ProtocolTypeNvme: u32 = 3;
pub const NVMeDataTypeIdentify: u32 = 1;
pub const NVMeDataTypeLogPage: u32 = 2;
pub const NVME_IDENTIFY_CNS_CONTROLLER: u32 = 1;
pub const NVME_LOG_PAGE_HEALTH_INFO: u32 = 2;

/// STORAGE_REINITIALIZE_MEDIA (Windows Server 2022 / Win10 21H1+; SanitizeOption bits only apply to NVMe).
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct STORAGE_REINITIALIZE_MEDIA {
    pub Version: u32,
    pub Size: u32,
    pub TimeoutInSeconds: u32,
    pub SanitizeOption: u32, // bits 0..3 SanitizeMethod, bit 4 DisallowUnrestrictedSanitizeExit
}
pub const StorageSanitizeMethodDefault: u32 = 0;
pub const StorageSanitizeMethodBlockErase: u32 = 1;
pub const StorageSanitizeMethodCryptoErase: u32 = 2;

/// Legacy SMART IOCTL structures (packed, as in ntdisk.h).
#[repr(C, packed)]
#[derive(Default, Clone, Copy)]
pub struct IDEREGS {
    pub bFeaturesReg: u8,
    pub bSectorCountReg: u8,
    pub bSectorNumberReg: u8,
    pub bCylLowReg: u8,
    pub bCylHighReg: u8,
    pub bDriveHeadReg: u8,
    pub bCommandReg: u8,
    pub bReserved: u8,
}
#[repr(C, packed)]
#[derive(Default, Clone, Copy)]
pub struct SENDCMDINPARAMS {
    pub cBufferSize: u32,
    pub irDriveRegs: IDEREGS,
    pub bDriveNumber: u8,
    pub bReserved: [u8; 3],
    pub dwReserved: [u32; 4],
    pub bBuffer: [u8; 1],
}
#[repr(C, packed)]
#[derive(Default, Clone, Copy)]
pub struct GETVERSIONINPARAMS {
    pub bVersion: u8,
    pub bRevision: u8,
    pub bReserved: u8,
    pub bIDEDeviceMap: u8,
    pub fCapabilities: u32,
    pub dwReserved: [u32; 4],
}
/// SENDCMDOUTPARAMS header size: cBufferSize(4) + DRIVERSTATUS(12).
pub const SENDCMDOUT_HDR: usize = 16;
pub const ATA_ID_CMD: u8 = 0xEC;
pub const SMART_CMD: u8 = 0xB0;
pub const SMART_READ_DATA: u8 = 0xD0;
pub const SMART_READ_THRESHOLDS: u8 = 0xD1;
pub const SMART_CYL_LOW: u8 = 0x4F;
pub const SMART_CYL_HI: u8 = 0xC2;

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct DISK_EXTENT {
    pub DiskNumber: u32,
    pub _pad: u32,
    pub StartingOffset: i64,
    pub ExtentLength: i64,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        sa: *mut c_void,
        disposition: u32,
        flags: u32,
        template: HANDLE,
    ) -> HANDLE;
    pub fn CloseHandle(h: HANDLE) -> BOOL;
    pub fn DeviceIoControl(
        h: HANDLE,
        code: u32,
        inbuf: *const c_void,
        inlen: u32,
        outbuf: *mut c_void,
        outlen: u32,
        returned: *mut u32,
        overlapped: *mut c_void,
    ) -> BOOL;
    pub fn ReadFile(h: HANDLE, buf: *mut c_void, n: u32, read: *mut u32, ov: *mut c_void) -> BOOL;
    pub fn WriteFile(
        h: HANDLE,
        buf: *const c_void,
        n: u32,
        written: *mut u32,
        ov: *mut c_void,
    ) -> BOOL;
    pub fn SetFilePointerEx(h: HANDLE, dist: i64, newpos: *mut i64, method: u32) -> BOOL;
    pub fn FlushFileBuffers(h: HANDLE) -> BOOL;
    pub fn GetFileSizeEx(h: HANDLE, size: *mut i64) -> BOOL;
    pub fn SetEndOfFile(h: HANDLE) -> BOOL;
    pub fn VirtualAlloc(addr: *mut c_void, size: usize, ty: u32, protect: u32) -> *mut c_void;
    pub fn VirtualFree(addr: *mut c_void, size: usize, ty: u32) -> BOOL;
    pub fn FindFirstVolumeW(name: *mut u16, len: u32) -> HANDLE;
    pub fn FindNextVolumeW(h: HANDLE, name: *mut u16, len: u32) -> BOOL;
    pub fn FindVolumeClose(h: HANDLE) -> BOOL;
    pub fn GetVolumePathNamesForVolumeNameW(
        vol: *const u16,
        names: *mut u16,
        len: u32,
        ret: *mut u32,
    ) -> BOOL;
    pub fn GetSystemWindowsDirectoryW(buf: *mut u16, len: u32) -> u32;
    pub fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    pub fn FreeConsole() -> BOOL;
}

#[link(name = "shell32")]
unsafe extern "system" {
    pub fn IsUserAnAdmin() -> BOOL;
    pub fn ShellExecuteW(
        hwnd: *mut c_void,
        op: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
    ) -> isize;
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Owned Win32 handle, closed on drop.
pub struct Handle(pub HANDLE);
unsafe impl Send for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.0) };
        }
    }
}

pub fn open(path: &str, access: u32, flags: u32) -> io::Result<Handle> {
    let w = wide(path);
    let h = unsafe {
        CreateFileW(
            w.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(Handle(h))
    }
}

/// DeviceIoControl with raw byte buffers. Returns bytes written to `out`.
pub fn ioctl(h: &Handle, code: u32, inp: &[u8], out: &mut [u8]) -> io::Result<usize> {
    let mut ret = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            h.0,
            code,
            if inp.is_empty() {
                std::ptr::null()
            } else {
                inp.as_ptr().cast()
            },
            inp.len() as u32,
            if out.is_empty() {
                std::ptr::null_mut()
            } else {
                out.as_mut_ptr().cast()
            },
            out.len() as u32,
            &mut ret,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(ret as usize)
    }
}

pub fn ioctl_none(h: &Handle, code: u32) -> io::Result<()> {
    ioctl(h, code, &[], &mut []).map(|_| ())
}

/// View a POD struct as bytes / read a POD struct from bytes.
pub fn as_bytes<T: Copy>(v: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts((v as *const T).cast::<u8>(), std::mem::size_of::<T>()) }
}
pub fn read_pod<T: Copy + Default>(buf: &[u8], off: usize) -> T {
    let mut v = T::default();
    let n = std::mem::size_of::<T>().min(buf.len().saturating_sub(off));
    unsafe {
        std::ptr::copy_nonoverlapping(buf.as_ptr().add(off), (&mut v as *mut T).cast::<u8>(), n)
    };
    v
}

/// Page-aligned buffer (VirtualAlloc) — required for FILE_FLAG_NO_BUFFERING I/O.
pub struct AlignedBuf {
    ptr: *mut u8,
    len: usize,
}
unsafe impl Send for AlignedBuf {}
impl AlignedBuf {
    pub fn new(len: usize) -> io::Result<Self> {
        let p = unsafe {
            VirtualAlloc(
                std::ptr::null_mut(),
                len,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            )
        };
        if p.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { ptr: p.cast(), len }) // VirtualAlloc memory is zeroed
    }
    pub fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}
impl Drop for AlignedBuf {
    fn drop(&mut self) {
        unsafe { VirtualFree(self.ptr.cast(), 0, MEM_RELEASE) };
    }
}
