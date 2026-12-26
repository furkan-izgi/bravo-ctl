use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;

use windows::core::{HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;

use crate::ec::registers::{
    is_forbidden_g2, is_write_allowed, WinIoPhysStruct, EC_MMIO_BASE, EC_MMIO_SIZE,
    IOCTL_WINIO_MAPPHYSTOLIN, IOCTL_WINIO_UNMAPPHYSADDR,
};
use crate::ec::EcBackend;
use crate::model::{BackendKind, ControllerError, Result};

const WINIO_DEVICE_PATH_UTF16: &[u16] = &[
    b'\\' as u16,
    b'\\' as u16,
    b'.' as u16,
    b'\\' as u16,
    b'W' as u16,
    b'I' as u16,
    b'N' as u16,
    b'I' as u16,
    b'O' as u16,
    0,
];

struct OwnedHandle(HANDLE);

// Win32 kernel device handles may be moved safely between threads.
unsafe impl Send for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            if let Err(err) = unsafe { CloseHandle(self.0) } {
                eprintln!("WINIO CloseHandle failed: {err}");
            }
        }
    }
}

struct MappedEcWindow<'a> {
    handle: &'a OwnedHandle,
    phys: WinIoPhysStruct,
    map_size: usize,
    is_mapped: bool,
}

impl<'a> MappedEcWindow<'a> {
    fn map(handle: &'a OwnedHandle, aligned_offset: u8, size: usize) -> Result<Self> {
        if (aligned_offset & 3) != 0 || (size & 3) != 0 || size == 0 {
            return Err(ControllerError::Io(format!(
                "Unaligned WINIO EC mapping request: offset=0x{aligned_offset:02X}, size={size}"
            )));
        }
        if aligned_offset as usize + size > EC_MMIO_SIZE {
            return Err(ControllerError::Io(format!(
                "WINIO EC mapping out of bounds: offset=0x{aligned_offset:02X}, size={size}"
            )));
        }

        let mut phys = WinIoPhysStruct {
            size: size as u64,
            phys_addr: EC_MMIO_BASE + aligned_offset as u64,
            ..Default::default()
        };
        let mut bytes_returned: u32 = 0;

        unsafe {
            DeviceIoControl(
                handle.0,
                IOCTL_WINIO_MAPPHYSTOLIN,
                Some(&mut phys as *mut WinIoPhysStruct as *const c_void),
                size_of::<WinIoPhysStruct>() as u32,
                Some(&mut phys as *mut WinIoPhysStruct as *mut c_void),
                size_of::<WinIoPhysStruct>() as u32,
                Some(&mut bytes_returned),
                None,
            )
            .map_err(|e| {
                ControllerError::Io(format!(
                    "WINIO MAPPHYSTOLIN failed at 0x{:08X}: {e}",
                    phys.phys_addr
                ))
            })?;
        }

        if bytes_returned as usize != size_of::<WinIoPhysStruct>() {
            let guard = Self {
                handle,
                phys,
                map_size: size,
                is_mapped: phys.linear_addr != 0,
            };
            drop(guard);
            return Err(ControllerError::Io(format!(
                "WINIO MAPPHYSTOLIN short response: {bytes_returned} bytes"
            )));
        }

        // KernCoreLib64.Sys can return STATUS_SUCCESS with a null linear address on HalTranslateBusAddress failure.
        if phys.linear_addr == 0 {
            return Err(ControllerError::Io(format!(
                "WINIO MAPPHYSTOLIN returned null linear address for 0x{:08X}",
                phys.phys_addr
            )));
        }

        let window = Self {
            handle,
            phys,
            map_size: size,
            is_mapped: true,
        };

        if (window.phys.linear_addr as usize & 3) != 0 {
            return Err(ControllerError::Io(format!(
                "WINIO returned unaligned linear address 0x{:X}",
                window.phys.linear_addr
            )));
        }

        Ok(window)
    }

    fn read_u32_at(&self, rel_offset: usize) -> Result<u32> {
        if (rel_offset & 3) != 0 || rel_offset + 4 > self.map_size {
            return Err(ControllerError::Io(format!(
                "WINIO read_u32_at out of bounds or unaligned: 0x{rel_offset:02X}"
            )));
        }
        let ptr = (self.phys.linear_addr as usize + rel_offset) as *const u32;
        Ok(unsafe { ptr::read_volatile(ptr) })
    }

    fn write_u32_at(&mut self, rel_offset: usize, value: u32) -> Result<()> {
        if (rel_offset & 3) != 0 || rel_offset + 4 > self.map_size {
            return Err(ControllerError::Io(format!(
                "WINIO write_u32_at out of bounds or unaligned: 0x{rel_offset:02X}"
            )));
        }
        let ptr = (self.phys.linear_addr as usize + rel_offset) as *mut u32;
        unsafe { ptr::write_volatile(ptr, value) };
        Ok(())
    }
}

impl Drop for MappedEcWindow<'_> {
    fn drop(&mut self) {
        if !self.is_mapped {
            return;
        }
        let mut bytes_returned: u32 = 0;
        let result = unsafe {
            DeviceIoControl(
                self.handle.0,
                IOCTL_WINIO_UNMAPPHYSADDR,
                Some(&self.phys as *const WinIoPhysStruct as *const c_void),
                size_of::<WinIoPhysStruct>() as u32,
                None,
                0,
                Some(&mut bytes_returned),
                None,
            )
        };
        if let Err(err) = result {
            eprintln!(
                "WINIO UNMAPPHYSADDR failed for 0x{:08X}: {err}",
                self.phys.phys_addr
            );
        }
    }
}

pub struct WinIoBackend {
    handle: OwnedHandle,
}

impl WinIoBackend {
    pub fn open() -> Result<Self> {
        let handle = unsafe {
            CreateFileW(
                PCWSTR::from_raw(WINIO_DEVICE_PATH_UTF16.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0),
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                HANDLE(ptr::null_mut()),
            )
        }
        .map_err(|err| {
            if err.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0) {
                ControllerError::PermissionDenied(format!(r"Cannot open \\.\WINIO: {err}"))
            } else {
                ControllerError::BackendUnavailable(format!(r"Cannot open \\.\WINIO: {err}"))
            }
        })?;

        Ok(Self {
            handle: OwnedHandle(handle),
        })
    }
}

impl EcBackend for WinIoBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::WinIo
    }

    fn supports_offset(&self, _offset: u8) -> bool {
        true
    }

    fn read_byte(&mut self, offset: u8) -> Result<u8> {
        let aligned = offset & !3;
        let shift = ((offset & 3) as u32) * 8;
        let window = MappedEcWindow::map(&self.handle, aligned, 4)?;
        let dword = window.read_u32_at(0)?;
        Ok(((dword >> shift) & 0xFF) as u8)
    }

    fn write_byte(&mut self, offset: u8, value: u8) -> Result<()> {
        if is_forbidden_g2(offset) || !is_write_allowed(offset) {
            return Err(ControllerError::DisallowedRegister(offset));
        }
        let aligned = offset & !3;
        let shift = ((offset & 3) as u32) * 8;
        let mask = 0xFFu32 << shift;
        let mut window = MappedEcWindow::map(&self.handle, aligned, 4)?;
        let current = window.read_u32_at(0)?;
        let updated = (current & !mask) | ((value as u32) << shift);
        window.write_u32_at(0, updated)
    }

    fn read_dump(&mut self) -> Result<([u8; EC_MMIO_SIZE], bool)> {
        let window = MappedEcWindow::map(&self.handle, 0, EC_MMIO_SIZE)?;
        let mut dump = [0u8; EC_MMIO_SIZE];
        for offset in (0..EC_MMIO_SIZE).step_by(4) {
            let dword = window.read_u32_at(offset)?;
            dump[offset..offset + 4].copy_from_slice(&dword.to_le_bytes());
        }
        Ok((dump, true))
    }
}
