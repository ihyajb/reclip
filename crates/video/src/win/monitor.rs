//! Desktop duplication for OpenGL games that fill a monitor. NVIDIA shows those
//! without the Windows compositor. While any WGC session is open Windows then
//! draws the mouse where the player cannot see it. Duplication leaves it alone.
//! It sees the whole monitor, so use it only while the game covers all of it.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT},
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::{
                ClientToScreen, DeleteObject, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONULL,
                MONITORINFO, MonitorFromWindow,
            },
        },
        System::Performance::QueryPerformanceFrequency,
        UI::WindowsAndMessaging::*,
    },
    core::{BOOL, Interface},
};

use super::graphics;
use crate::{
    Target,
    timing::{Cadence, SECOND, Size, qpc_ticks},
};

/// Tabbing in briefly leaves other windows on screen. Skip those pictures, but
/// switch at once so the mouse doesn't blink.
const SETTLE: u64 = 3 * SECOND / 10;
const RECHECK: Duration = Duration::from_secs(1);
/// Newer Windows versions can refuse these games every time. Each try interrupts
/// window capture, so stop until the player comes back to the game.
const MAX_FAILURES: u32 = 5;
/// Duplication that lasted this long works on this PC.
const PROVEN: Duration = Duration::from_secs(10);

/// Duplication stays bound to a particular output, even if a borderless
/// window jumps directly to another display at the same resolution.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Display {
    monitor: HMONITOR,
    area: RECT,
}

impl Display {
    fn matches(self, desc: &DXGI_OUTPUT_DESC) -> bool {
        desc.AttachedToDesktop.as_bool()
            && desc.Monitor == self.monitor
            && desc.DesktopCoordinates == self.area
    }

    pub fn still_covered(self, current: Option<Self>) -> bool {
        current == Some(self)
    }

    pub fn fits(self, size: Size) -> bool {
        self.area.right - self.area.left == size.width as i32
            && self.area.bottom - self.area.top == size.height as i32
    }
}

/// The monitor this window fills. Check focus separately, so window capture
/// can skip the geometry queries between checks for an OpenGL context.
fn fullscreen(hwnd: HWND) -> Option<Display> {
    unsafe {
        let mut client = RECT::default();
        let mut origin = POINT::default();
        GetClientRect(hwnd, &mut client).ok()?;
        if !ClientToScreen(hwnd, &mut origin).as_bool() {
            return None;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if monitor.is_invalid() || !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let area = info.rcMonitor;
        (origin.x == area.left
            && origin.y == area.top
            && client.right == area.right - area.left
            && client.bottom == area.bottom - area.top)
            .then_some(Display { monitor, area })
    }
}

/// NVIDIA's OpenGL driver gives each process that uses it hidden helper windows.
/// Finding one needs no handle to the game.
fn nvidia_opengl(pid: u32) -> bool {
    struct Search {
        pid: u32,
        found: bool,
    }
    unsafe extern "system" fn visit(hwnd: HWND, context: LPARAM) -> BOOL {
        // SAFETY: EnumWindows is synchronous, so the search outlives each call.
        unsafe {
            let search = &mut *(context.0 as *mut Search);
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == search.pid {
                let mut class = [0u16; 32];
                let len = GetClassNameW(hwnd, &mut class).max(0) as usize;
                search.found = class[..len]
                    .iter()
                    .copied()
                    .eq("NVOpenGLPbuffer".encode_utf16());
            }
            (!search.found).into()
        }
    }
    let mut search = Search { pid, found: false };
    unsafe {
        // Stopping early also reports an error.
        let _ = EnumWindows(Some(visit), LPARAM((&raw mut search) as isize));
    }
    search.found
}

/// Copies took up to 30 ms while a game kept the GPU busy. One canvas more than
/// can wait at once keeps the one the encoder is reading intact.
fn canvas_count(fps: u32) -> usize {
    fps.div_ceil(30) as usize + 2
}

/// How long to stay on the window after this many failures in a row.
fn retry_delay(failures: u32) -> Option<Duration> {
    (failures < MAX_FAILURES).then(|| Duration::from_millis(50 << failures))
}

struct Failure {
    display: Display,
    at: Instant,
    count: u32,
}

/// Decides when the monitor should replace the window as the picture source.
pub(super) struct Policy {
    target: Target,
    opengl: bool,
    next_probe: Option<Instant>,
    failure: Option<Failure>,
}

impl Policy {
    pub fn new(target: Target) -> Self {
        Self {
            target,
            opengl: false,
            next_probe: None,
            failure: None,
        }
    }

    // Windowed and background games rarely need a new probe. Once we
    // detect OpenGL, check focus and monitor coverage on every frame.
    fn should_probe(&mut self, now: Instant) -> bool {
        if self.opengl {
            return true;
        }
        if self.next_probe.is_some_and(|at| at > now) {
            return false;
        }
        self.next_probe = Some(now + Duration::from_millis(125));
        true
    }

    pub fn wanted(&mut self) -> Option<Display> {
        if !self.should_probe(Instant::now()) {
            return None;
        }
        if unsafe { GetForegroundWindow() } != self.target.handle() {
            self.failure = None;
            return None;
        }
        let display = fullscreen(self.target.handle())?;
        if !self.opengl {
            // Some games create their context after the window appears.
            self.next_probe = Some(Instant::now() + RECHECK);
            self.opengl = nvidia_opengl(self.target.pid);
        }
        (self.opengl && self.allowed(display)).then_some(display)
    }

    fn allowed(&mut self, display: Display) -> bool {
        let Some(previous) = &self.failure else {
            return true;
        };
        if previous.display != display {
            // An unsupported monitor on another GPU shouldn't prevent a
            // direct move back to a working one.
            self.failure = None;
            return true;
        }
        retry_delay(previous.count).is_some_and(|delay| previous.at.elapsed() >= delay)
    }

    /// Go back to window capture. A game taking over the display often breaks
    /// duplication once, so only repeated failures wait longer or give up.
    pub fn failed(&mut self, display: Display) {
        let count = self
            .failure
            .as_ref()
            .filter(|last| last.display == display && last.at.elapsed() <= PROVEN)
            .map_or(1, |last| last.count.saturating_add(1));
        self.failure = Some(Failure {
            display,
            count,
            at: Instant::now(),
        });
    }
}

fn canvas(device: &ID3D11Device, size: Size) -> Result<ID3D11Texture2D> {
    let mut surface = None;
    unsafe {
        device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: size.width,
                Height: size.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: (D3D11_RESOURCE_MISC_GDI_COMPATIBLE | D3D11_RESOURCE_MISC_SHARED).0
                    as u32,
            },
            None,
            Some(&mut surface),
        )?;
    }
    surface.context("D3D11 returned no monitor surface")
}

/// Keeps the hotspot of the latest cursor. Reading it allocates two bitmaps.
#[derive(Default)]
struct Cursor(Option<(HCURSOR, POINT)>);

impl Cursor {
    fn hotspot(&mut self, cursor: HCURSOR) -> Result<POINT> {
        if let Some((known, hotspot)) = self.0
            && known == cursor
        {
            return Ok(hotspot);
        }
        let mut icon = ICONINFO::default();
        unsafe {
            GetIconInfo(cursor.into(), &mut icon)?;
            let _ = DeleteObject(icon.hbmMask.into());
            let _ = DeleteObject(icon.hbmColor.into());
        }
        let hotspot = POINT {
            x: icon.xHotspot as i32,
            y: icon.yHotspot as i32,
        };
        self.0 = Some((cursor, hotspot));
        Ok(hotspot)
    }

    fn draw(&mut self, surface: &ID3D11Texture2D, area: RECT) -> Result<()> {
        let mut info = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetCursorInfo(&mut info)? };
        if info.flags != CURSOR_SHOWING {
            return Ok(());
        }
        let hotspot = self.hotspot(info.hCursor)?;
        let surface: IDXGISurface1 = surface.cast()?;
        unsafe {
            let drawn = DrawIconEx(
                surface.GetDC(false)?,
                info.ptScreenPos.x - area.left - hotspot.x,
                info.ptScreenPos.y - area.top - hotspot.y,
                info.hCursor.into(),
                0,
                0,
                0,
                None,
                DI_NORMAL,
            );
            surface.ReleaseDC(None)?;
            Ok(drawn?)
        }
    }
}

/// Copying the desktop waits for the game on the GPU. Do it on a device of its
/// own, or each copy also holds up the encoder's work queued behind it.
struct Canvas {
    surface: ID3D11Texture2D,
    /// The same texture on the encoder's device. Read it only once copied.
    shared: ID3D11Texture2D,
    copied: ID3D11Query,
}

impl Canvas {
    fn new(device: &ID3D11Device, encoder: &ID3D11Device, size: Size) -> Result<Self> {
        let mut copied = None;
        unsafe {
            device.CreateQuery(
                &D3D11_QUERY_DESC {
                    Query: D3D11_QUERY_EVENT,
                    MiscFlags: 0,
                },
                Some(&mut copied),
            )?;
        }
        let surface = canvas(device, size)?;
        let mut shared = None;
        unsafe {
            let handle = surface.cast::<IDXGIResource>()?.GetSharedHandle()?;
            encoder.OpenSharedResource(handle, &mut shared)?;
        }
        Ok(Self {
            surface,
            shared: shared.context("D3D11 returned no shared surface")?,
            copied: copied.context("D3D11 returned no query")?,
        })
    }

    fn ready(&self, context: &ID3D11DeviceContext) -> Result<bool> {
        // The bindings report "not yet" as success, so read the flag as well.
        // acquire already flushed this query immediately after End.
        let mut done = BOOL(0);
        unsafe {
            context.GetData(
                &self.copied,
                Some((&raw mut done).cast()),
                size_of::<BOOL>() as u32,
                D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
            )?;
        }
        // A failed query must release the queue and resume window capture.
        Ok(done.as_bool())
    }
}

pub(super) struct Monitor {
    target: Target,
    pub display: Display,
    output: IDXGIOutput,
    duplication: IDXGIOutputDuplication,
    context: ID3D11DeviceContext,
    /// GDI-compatible, because duplication reports the mouse separately.
    canvases: Vec<Canvas>,
    /// Canvas index and time, oldest first.
    pending: VecDeque<(usize, u64)>,
    next_canvas: usize,
    pointer: bool,
    cursor: Cursor,
    frequency: u64,
    ready_after: u64,
}

impl Monitor {
    pub fn new(
        target: Target,
        display: Display,
        encoder: &ID3D11Device,
        size: Size,
        fps: u32,
    ) -> Result<Self> {
        unsafe {
            let adapter = encoder.cast::<IDXGIDevice>()?.GetAdapter()?;
            let output = (0..)
                .map_while(|index| adapter.EnumOutputs(index).ok())
                .find(|output| output.GetDesc().is_ok_and(|desc| display.matches(&desc)))
                .context("The selected monitor is unavailable on the encoder's GPU")?;
            let device = graphics::device(Some(&adapter))?;
            let duplication = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
            let mode = duplication.GetDesc();
            ensure!(
                matches!(
                    mode.Rotation,
                    DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED
                ) && mode.ModeDesc.Format == DXGI_FORMAT_B8G8R8A8_UNORM
                    && (mode.ModeDesc.Width, mode.ModeDesc.Height) == (size.width, size.height),
                "The monitor doesn't match the game window"
            );
            let mut frequency = 0;
            QueryPerformanceFrequency(&mut frequency)?;
            Ok(Self {
                target,
                display,
                output,
                duplication,
                context: device.GetImmediateContext()?,
                canvases: (0..canvas_count(fps))
                    .map(|_| Canvas::new(&device, encoder, size))
                    .collect::<Result<_>>()?,
                pending: VecDeque::new(),
                next_canvas: 0,
                pointer: false,
                cursor: Cursor::default(),
                frequency: frequency.try_into().context("Invalid clock frequency")?,
                ready_after: super::now() + SETTLE,
            })
        }
    }

    /// Selection happens before the vblank wait. Recheck before copying and
    /// again before publishing a queued texture, even on a DXGI timeout.
    fn check_display(&self) -> Result<()> {
        let hwnd = self.target.handle();
        ensure!(
            unsafe { GetForegroundWindow() } == hwnd
                && self.target.alive()
                && self.display.still_covered(fullscreen(hwnd)),
            "The game no longer covers the captured monitor"
        );
        Ok(())
    }

    /// The next finished picture and its time in 100 ns units. An error means
    /// the display changed and window capture has to take over.
    pub fn next(&mut self, cadence: &mut Cadence) -> Result<Option<(ID3D11Texture2D, u64)>> {
        // Finished copies need collecting even when nothing new appears, so
        // wait for the display rather than for a new picture.
        if unsafe { self.output.WaitForVBlank() }.is_err() {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.acquire(cadence)?;
        let Some(&(index, qpc)) = self.pending.front() else {
            return Ok(None);
        };
        let canvas = &self.canvases[index];
        if !canvas.ready(&self.context)? {
            return Ok(None);
        }
        self.check_display()?;
        self.pending.pop_front();
        Ok(Some((canvas.shared.clone(), qpc)))
    }

    fn acquire(&mut self, cadence: &mut Cadence) -> Result<()> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        unsafe {
            match self
                .duplication
                .AcquireNextFrame(0, &mut info, &mut resource)
            {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(()),
                other => other?,
            }
        }
        let copied = self.copy(&info, resource, cadence);
        unsafe { self.duplication.ReleaseFrame()? };
        let Some(qpc) = copied? else {
            return Ok(());
        };
        let canvas = &self.canvases[self.next_canvas];
        if self.pointer {
            // A missing mouse is better than a missing recording.
            let _ = self.cursor.draw(&canvas.surface, self.display.area);
        }
        unsafe {
            self.context.End(&canvas.copied);
            self.context.Flush();
        }
        self.pending.push_back((self.next_canvas, qpc));
        self.next_canvas = (self.next_canvas + 1) % self.canvases.len();
        Ok(())
    }

    fn copy(
        &mut self,
        info: &DXGI_OUTDUPL_FRAME_INFO,
        resource: Option<IDXGIResource>,
        cadence: &mut Cadence,
    ) -> Result<Option<u64>> {
        if info.LastMouseUpdateTime != 0 {
            self.pointer = info.PointerPosition.Visible.as_bool();
        }
        // Zero means that only the mouse moved.
        if info.LastPresentTime <= 0 {
            return Ok(None);
        }
        let qpc = qpc_ticks(info.LastPresentTime as u64, self.frequency);
        // Compare presentation times. An old desktop picture can arrive
        // after the settling interval if the GPU was busy.
        if self.pending.len() + 1 == self.canvases.len()
            || qpc < self.ready_after
            || !cadence.accept(qpc)
        {
            return Ok(None);
        }
        self.check_display()?;
        let image: ID3D11Texture2D = resource.context("Missing monitor picture")?.cast()?;
        let canvas = &self.canvases[self.next_canvas];
        unsafe { self.context.CopyResource(&canvas.surface, &image) };
        Ok(Some(qpc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EncoderSettings, timing::Format};

    fn display(id: usize, left: i32) -> Display {
        Display {
            monitor: HMONITOR(std::ptr::without_provenance_mut(id)),
            area: RECT {
                left,
                top: 0,
                right: left + 1920,
                bottom: 1080,
            },
        }
    }

    #[test]
    fn skip_idle_geometry_probes_but_always_recheck_an_opengl_game() {
        let mut policy = Policy::new(Target { hwnd: 1, pid: 1 });
        let now = Instant::now();
        assert!(policy.should_probe(now));
        assert!(!policy.should_probe(now + Duration::from_millis(16)));
        assert!(policy.should_probe(now + Duration::from_millis(125)));
        policy.next_probe = Some(now + RECHECK);
        assert!(!policy.should_probe(now + Duration::from_millis(250)));
        policy.opengl = true;
        assert!(policy.should_probe(now + Duration::from_millis(251)));
        assert!(policy.should_probe(now + Duration::from_millis(252)));
    }

    #[test]
    fn a_focused_game_can_jump_directly_to_a_same_size_monitor() {
        let first = display(1, 0);
        let second = display(2, -1920);
        let size = Size {
            width: 1920,
            height: 1080,
        };
        assert!(first.fits(size) && second.fits(size));
        assert!(!second.fits(Size {
            width: 2560,
            height: 1440
        }));
        assert!(first.still_covered(Some(first)));
        // No intervening focus loss for the source or queued frame to notice.
        assert!(!first.still_covered(Some(second)));
        assert!(!first.still_covered(Some(display(1, -1920))));
        assert!(!first.still_covered(Some(display(2, 0))));
        assert!(!first.still_covered(None));
        assert!(second.still_covered(Some(second)));
    }

    #[test]
    fn a_monitor_on_another_gpu_cannot_disable_duplication_on_return() {
        let mut policy = Policy::new(Target { hwnd: 1, pid: 1 });
        let other = display(1, 0);
        let game = display(2, -1920);
        for _ in 0..MAX_FAILURES {
            policy.failed(other);
        }
        assert!(!policy.allowed(other));
        assert!(policy.allowed(game));
        assert!(policy.failure.is_none());
    }

    #[test]
    fn only_an_attached_output_at_the_selected_bounds_can_be_duplicated() {
        let selected = display(1, -1920);
        let mut desc = DXGI_OUTPUT_DESC {
            AttachedToDesktop: true.into(),
            Monitor: selected.monitor,
            DesktopCoordinates: selected.area,
            ..Default::default()
        };
        assert!(selected.matches(&desc));
        assert!(!display(2, -1920).matches(&desc));
        assert!(!display(1, 0).matches(&desc));
        desc.AttachedToDesktop = false.into();
        assert!(!selected.matches(&desc));
    }

    /// Pixels that aren't black, read back from the GPU.
    fn lit(device: &ID3D11Device, picture: &ID3D11Texture2D, size: Size) -> Result<usize> {
        let staging = graphics::texture(device, size, DXGI_FORMAT_B8G8R8A8_UNORM, true)?;
        unsafe {
            let context = device.GetImmediateContext()?;
            context.CopyResource(&staging, picture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let mut count = 0;
            for y in 0..size.height as usize {
                let row = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                let row = std::slice::from_raw_parts(row, size.width as usize * 4);
                count += row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[..3] != [0; 3])
                    .count();
            }
            context.Unmap(&staging, 0);
            Ok(count)
        }
    }

    #[test]
    fn one_failure_retries_quickly_and_repeats_back_off() {
        assert!(retry_delay(1).unwrap() <= Duration::from_millis(100));
        assert!(retry_delay(2) > retry_delay(1));
        assert_eq!(retry_delay(MAX_FAILURES), None);
        let tries: Duration = (1..MAX_FAILURES).filter_map(retry_delay).sum();
        assert!(tries < Duration::from_secs(3));
    }

    #[test]
    #[ignore = "needs a visible mouse and a GPU with video processing"]
    fn the_mouse_is_drawn_into_a_surface_the_scaler_accepts() -> Result<()> {
        let device = graphics::device(None)?;
        let size = Size {
            width: 256,
            height: 256,
        };
        let surface = canvas(&device, size)?;
        let mut position = POINT::default();
        unsafe {
            let mut view = None;
            device.CreateRenderTargetView(&surface, None, Some(&mut view))?;
            let context = device.GetImmediateContext()?;
            context.ClearRenderTargetView(&view.context("No view")?, &[0., 0., 0., 1.]);
            GetCursorPos(&mut position)?;
        }
        assert_eq!(lit(&device, &surface, size)?, 0);
        // Pretend that the mouse is in the middle of a small monitor.
        let area = RECT {
            left: position.x - 128,
            top: position.y - 128,
            right: position.x + 128,
            bottom: position.y + 128,
        };
        let mut cursor = Cursor::default();
        // The text cursor inverts the picture, so an even count would undo it.
        for _ in 0..201 {
            cursor.draw(&surface, area)?;
        }
        let drawn = lit(&device, &surface, size)?;
        assert!((20..20_000).contains(&drawn), "{drawn} pixels");

        let settings = EncoderSettings {
            max_height: 256,
            fps: 60,
            bitrate: 1_000_000,
        };
        let format = Format::for_window(size, settings, true);
        let nv12 = graphics::texture(&device, format.size, DXGI_FORMAT_NV12, false)?;
        graphics::Scaler::new(&device, size, format)?.blit(&surface, &nv12, 0)
    }
}
