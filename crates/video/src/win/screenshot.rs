//! One picture at the game's own size, for a screenshot. The GPU copies it
//! beside the recording, and it is read once that is done, so neither waits.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, ensure};
use windows::Win32::Graphics::{
    Direct3D11::{
        D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, ID3D11Device,
        ID3D11Texture2D,
    },
    Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_ERROR_WAS_STILL_DRAWING},
};

use super::{capture::Frame, graphics};
use crate::{Event, Image, ScreenshotRequest, timing::Size};

/// A game that draws sends a picture well before this.
const STILL: Duration = Duration::from_millis(250);
const PATIENCE: Duration = Duration::from_secs(3);

pub(super) struct Screenshots<'a> {
    device: &'a ID3D11Device,
    request: ScreenshotRequest,
    /// Since when a request waits for a picture, and whether one was forced.
    waiting: Option<(Instant, bool)>,
    copy: Option<(ID3D11Texture2D, Size)>,
}

impl<'a> Screenshots<'a> {
    pub fn new(device: &'a ID3D11Device, request: ScreenshotRequest) -> Self {
        Self {
            device,
            request,
            waiting: None,
            copy: None,
        }
    }

    /// Call for every pass of the capture loop. True asks for a fresh picture,
    /// since Windows sends nothing while a window stands still.
    pub fn update(&mut self, frame: Option<&Frame>, emit: &mut impl FnMut(Event)) -> bool {
        if let Some(result) = self.finished() {
            emit(Event::Screenshot(result.map_err(|e| format!("{e:#}"))));
        }
        if self.waiting.is_none() && self.copy.is_none() && self.request.take() {
            self.waiting = Some((Instant::now(), false));
        }
        let Some((since, forced)) = &mut self.waiting else {
            return false;
        };
        if let Some(frame) = frame {
            self.waiting = None;
            match self.start(frame) {
                Ok(copy) => self.copy = Some(copy),
                Err(e) => emit(Event::Screenshot(Err(format!("{e:#}")))),
            }
        } else if since.elapsed() > PATIENCE {
            self.waiting = None;
            let reason = "The game isn't sending any pictures.";
            emit(Event::Screenshot(Err(reason.into())));
        } else if since.elapsed() > STILL && !*forced {
            *forced = true;
            return true;
        }
        false
    }

    fn start(&self, frame: &Frame) -> Result<(ID3D11Texture2D, Size)> {
        let format = DXGI_FORMAT_B8G8R8A8_UNORM;
        let copy = graphics::texture(self.device, frame.size, format, true)?;
        // SAFETY: Both textures have the same size and format on one device.
        unsafe {
            let context = self.device.GetImmediateContext()?;
            context.CopyResource(&copy, &frame.texture()?);
            context.Flush();
        }
        Ok((copy, frame.size))
    }

    /// None while the GPU is still copying.
    fn finished(&mut self) -> Option<Result<Image>> {
        let (texture, size) = self.copy.as_ref()?;
        let result = read(self.device, texture, *size).transpose()?;
        self.copy = None;
        Some(result)
    }
}

impl Drop for Screenshots<'_> {
    fn drop(&mut self) {
        // Another encoder may take over. Let it answer the same request.
        if self.waiting.is_some() || self.copy.is_some() {
            self.request.ask();
        }
    }
}

fn read(device: &ID3D11Device, texture: &ID3D11Texture2D, size: Size) -> Result<Option<Image>> {
    let row = size.width as usize * 4;
    let mut bgra = Vec::new();
    // SAFETY: The staging texture stays mapped while its rows are copied, and
    // each row is checked to fit the pitch that Windows reports.
    unsafe {
        let context = device.GetImmediateContext()?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let flags = D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32;
        match context.Map(texture, 0, D3D11_MAP_READ, flags, Some(&mut mapped)) {
            Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING => return Ok(None),
            other => other.context("Reading the picture")?,
        }
        let pitch = mapped.RowPitch as usize;
        let data = mapped.pData.cast::<u8>();
        let usable = !data.is_null() && pitch >= row;
        if usable {
            bgra.reserve_exact(row * size.height as usize);
            for y in 0..size.height as usize {
                bgra.extend_from_slice(std::slice::from_raw_parts(data.add(y * pitch), row));
            }
        }
        context.Unmap(texture, 0);
        ensure!(usable, anyhow!("Unexpected picture layout"));
    }
    Ok(Some(Image {
        width: size.width,
        height: size.height,
        bgra,
    }))
}
