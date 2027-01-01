//! The hardware transform owns each sample until it has finished reading it.
//! IMFVideoSampleAllocatorEx recycles those surfaces only after the final
//! reference drops. An empty pool is a reason to skip a frame, never to wait.

use std::{ptr, slice};

use anyhow::{Context, Result, ensure};
use windows::{
    Win32::{
        Graphics::{
            Direct3D11::*,
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12},
                IDXGIDevice,
            },
        },
        Media::MediaFoundation::*,
    },
    core::Interface,
};

use super::graphics::{Scaler, texture};
use crate::{
    cpu::Conversion,
    timing::{Format, Size},
};

pub(super) fn attributes(count: u32) -> Result<IMFAttributes> {
    let mut attr = None;
    unsafe {
        MFCreateAttributes(&mut attr, count)?;
    }
    attr.context("Missing media attributes")
}

fn allocator(
    manager: &IMFDXGIDeviceManager,
    media_type: &IMFMediaType,
    hints: Option<&IMFAttributes>,
) -> Result<IMFVideoSampleAllocatorEx> {
    let mut ptr = ptr::null_mut();
    unsafe {
        MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut ptr)?;
        ensure!(!ptr.is_null(), "Missing DXGI allocator");
        let pool = IMFVideoSampleAllocatorEx::from_raw(ptr);
        pool.SetDirectXManager(manager)?;
        // Capture, scaling and encoding share this manager's device. Keep
        // binding hints, but don't request cross-device shared resources.
        // A keyed shared texture would require a mutex protocol with the MFT.
        let attrs = attributes(1)?;
        let mut flags = D3D11_BIND_RENDER_TARGET.0 as u32;
        if let Some(hints) = hints {
            flags |= hints.GetUINT32(&MF_SA_D3D11_BINDFLAGS).unwrap_or_default();
        }
        attrs.SetUINT32(
            &MF_SA_D3D11_BINDFLAGS,
            flags | D3D11_BIND_VIDEO_ENCODER.0 as u32,
        )?;
        if pool
            .InitializeSampleAllocatorEx(2, 8, &attrs, media_type)
            .is_err()
        {
            // Drivers exposing the video encoder through a private interop
            // layer can reject the optional encoder bind flag.
            attrs.SetUINT32(&MF_SA_D3D11_BINDFLAGS, flags)?;
            pool.InitializeSampleAllocatorEx(2, 8, &attrs, media_type)?;
        }
        Ok(pool)
    }
}

enum Path {
    Direct {
        allocator: IMFVideoSampleAllocatorEx,
        scaler: Scaler,
        flush: Option<ID3D11DeviceContext>,
    },
    Staged {
        scaler: Scaler,
        nv12: ID3D11Texture2D,
        staging: ID3D11Texture2D,
    },
    Cpu {
        conversion: Conversion,
        staging: ID3D11Texture2D,
    },
}

pub(super) struct Inputs {
    device: ID3D11Device,
    format: Format,
    size: Size,
    path: Path,
}

impl Inputs {
    pub fn new(
        device: &ID3D11Device,
        input: Size,
        format: Format,
        manager: Option<&IMFDXGIDeviceManager>,
        media_type: &IMFMediaType,
        hints: Option<&IMFAttributes>,
    ) -> Result<Self> {
        let path = if let Some(manager) = manager {
            Path::Direct {
                allocator: allocator(manager, media_type, hints)?,
                scaler: Scaler::new(device, input, format)?,
                // NVIDIA's MFT can consume the surface via a separate queue.
                // Submit pending conversion commands before handing it over.
                flush: unsafe {
                    let gpu = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()?;
                    (gpu.VendorId == 0x10de)
                        .then(|| device.GetImmediateContext())
                        .transpose()?
                },
            }
        } else {
            Self::software_path(device, input, format)?
        };
        Ok(Self {
            device: device.clone(),
            format,
            size: input,
            path,
        })
    }

    fn cpu_path(device: &ID3D11Device, input: Size, output: Size) -> Result<Path> {
        Ok(Path::Cpu {
            conversion: Conversion::new(input, output),
            staging: texture(device, input, DXGI_FORMAT_B8G8R8A8_UNORM, true)?,
        })
    }

    fn software_path(device: &ID3D11Device, input: Size, format: Format) -> Result<Path> {
        let path = || -> Result<Path> {
            Ok(Path::Staged {
                scaler: Scaler::new(device, input, format)?,
                nv12: texture(device, format.size, DXGI_FORMAT_NV12, false)?,
                staging: texture(device, format.size, DXGI_FORMAT_NV12, true)?,
            })
        };
        path().or_else(|_| Self::cpu_path(device, input, format.size))
    }

    pub fn convert(&mut self, bgra: &ID3D11Texture2D, size: Size) -> Result<Option<IMFSample>> {
        if size != self.size {
            if let Path::Direct { scaler, .. } = &mut self.path {
                *scaler = Scaler::new(&self.device, size, self.format)?;
            } else {
                self.path = Self::software_path(&self.device, size, self.format)?;
            }
            self.size = size;
        }
        let output = self.format.size;
        match &mut self.path {
            Path::Direct {
                allocator,
                scaler,
                flush,
            } => unsafe {
                let sample = match allocator.AllocateSample() {
                    Ok(s) => s,
                    Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => return Ok(None),
                    Err(e) => return Err(e.into()),
                };
                let buffer = sample.GetBufferByIndex(0)?;
                let surface = buffer.cast::<IMFDXGIBuffer>()?;
                let mut raw = ptr::null_mut();
                surface.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
                ensure!(!raw.is_null(), "Missing DXGI sample texture");
                let nv12 = ID3D11Texture2D::from_raw(raw);
                scaler.blit(bgra, &nv12, surface.GetSubresourceIndex()?)?;
                if let Some(context) = flush {
                    context.Flush();
                }
                // Allocators may pad rows or expose a read-only length.
                // A DXGI-aware transform can use its surface directly. For
                // drivers that also inspect length, advertise packed NV12.
                let length = buffer
                    .cast::<IMF2DBuffer>()
                    .and_then(|plane| plane.GetContiguousLength())
                    .unwrap_or(output.width * output.height * 3 / 2);
                let _ = buffer.SetCurrentLength(length);
                return Ok(Some(sample));
            },
            Path::Staged {
                scaler,
                nv12,
                staging,
            } => {
                if scaler.blit(bgra, nv12, 0).is_ok() {
                    return download(&self.device, nv12, staging, output, None).map(Some);
                }
                self.path = Self::cpu_path(&self.device, size, output)?;
            }
            Path::Cpu { .. } => {}
        }
        let Path::Cpu {
            conversion,
            staging,
        } = &self.path
        else {
            unreachable!()
        };
        download(
            &self.device,
            bgra,
            staging,
            output,
            Some((size, conversion)),
        )
        .map(Some)
    }
}

/// Unlock on every exit, including errors while parsing H.264 output.
pub(super) struct Locked<'a> {
    buffer: &'a IMFMediaBuffer,
    data: *mut u8,
    capacity: u32,
    len: u32,
}

impl<'a> Locked<'a> {
    pub fn new(buffer: &'a IMFMediaBuffer) -> Result<Self> {
        let (mut data, mut capacity, mut len) = (ptr::null_mut(), 0, 0);
        unsafe {
            buffer.Lock(&mut data, Some(&mut capacity), Some(&mut len))?;
        }
        let lock = Self {
            buffer,
            data,
            capacity,
            len,
        };
        ensure!(
            !lock.data.is_null() && lock.len <= lock.capacity,
            "Invalid media buffer"
        );
        Ok(lock)
    }

    pub fn bytes(&self) -> &[u8] {
        // The buffer remains locked for this borrow, and GetCurrentLength
        // includes only the initialized part of the allocation.
        unsafe { slice::from_raw_parts(self.data, self.len as usize) }
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.buffer.Unlock();
        }
    }
}

struct Mapped<'a>(&'a ID3D11DeviceContext, &'a ID3D11Texture2D);

impl Drop for Mapped<'_> {
    fn drop(&mut self) {
        unsafe {
            self.0.Unmap(self.1, 0);
        }
    }
}

/// Only used for the capped CPU encoder. Copy active bytes, never pitch padding.
fn download(
    device: &ID3D11Device,
    source: &ID3D11Texture2D,
    staging: &ID3D11Texture2D,
    output: Size,
    convert: Option<(Size, &Conversion)>,
) -> Result<IMFSample> {
    let width = output.width as usize;
    let height = output.height as usize;
    let luma = width * height;
    let bytes = luma * 3 / 2;
    unsafe {
        let context = device.GetImmediateContext()?;
        context.CopyResource(staging, source);
        let buffer = MFCreateMemoryBuffer(bytes as u32)?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        {
            let _unmap = Mapped(&context, staging);
            let src = mapped.pData.cast::<u8>();
            let pitch = mapped.RowPitch as usize;
            ensure!(!src.is_null(), "Missing D3D11 staging pixels");
            let lock = Locked::new(&buffer)?;
            ensure!(lock.capacity as usize >= bytes, "Media buffer too small");
            if let Some((input, converter)) = convert {
                let row_bytes = input.width as usize * 4;
                ensure!(pitch >= row_bytes, "Invalid BGRA row pitch");
                // Initialize every byte before forming the mutable Rust slice.
                lock.data.write_bytes(16, luma);
                lock.data.add(luma).write_bytes(128, luma / 2);
                converter.write(slice::from_raw_parts_mut(lock.data, bytes), |y| {
                    assert!(y < input.height as usize);
                    slice::from_raw_parts(src.add(y * pitch), row_bytes)
                });
            } else if pitch == width {
                // A packed NV12 staging surface has contiguous Y and UV
                // planes. One copy replaces 1,080 row copies at 720p.
                ptr::copy_nonoverlapping(src, lock.data, bytes);
            } else {
                ensure!(pitch >= width, "Invalid NV12 row pitch");
                for y in 0..height * 3 / 2 {
                    ptr::copy_nonoverlapping(src.add(y * pitch), lock.data.add(y * width), width);
                }
            }
        }
        buffer.SetCurrentLength(bytes as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        Ok(sample)
    }
}
