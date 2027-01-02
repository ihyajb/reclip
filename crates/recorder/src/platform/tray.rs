//! One hidden top-level window receives Explorer, taskbar and hotkey messages.
//! No keyboard hook, injected code or always-open gallery window is needed.
use std::{
    io,
    mem::size_of,
    ptr::{null, null_mut},
    sync::{
        Arc, OnceLock,
        mpsc::{Sender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use super::buttons::Buttons;
use crate::{Input, Notice, controller::MAX_PENDING_SAVES};
use anyhow::{Context as _, Result, bail};
use parking_lot::Mutex;
use reclip_core::{
    Action, Audio, Bind, Command, MicStatus, Modifiers, Snapshot, State, Trigger, log,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

mod overlay;

const CLASS: *const u16 = w!("Reclip.Tray.Window.v1");
const ICON_CLICK: u32 = WM_APP + 1;
const OPEN: u32 = WM_APP + 2;
const EXIT: u32 = WM_APP + 3;
const CLOSE: u32 = WM_APP + 4;
const ARM_HOTKEYS: u32 = WM_APP + 5;
const SHOW_NOTICE: u32 = WM_APP + 6;

/// The registration ID names the combination itself. That recognizes stale
/// posted messages from before a rebind, pause, or capture stop.
fn hotkey(trigger: Trigger) -> Option<(i32, HOT_KEY_MODIFIERS, u32)> {
    let Trigger::Key(key, held) = trigger else {
        return None;
    };
    let mut mods = 0;
    for (held, flag) in [
        (held.ctrl, MOD_CONTROL),
        (held.alt, MOD_ALT),
        (held.shift, MOD_SHIFT),
    ] {
        if held {
            mods |= flag;
        }
    }
    let key = u32::from(key.code());
    Some(((mods << 8 | key) as i32, mods, key))
}

/// Windows only reports an exact combination, so F8 alone stays silent while
/// a player sprints with Shift or crouches with Ctrl. List the combinations to
/// claim for that, each with the most specific shortcut it belongs to.
fn while_moving(active: &[Bind], wanted: &[Bind]) -> Vec<(Trigger, Trigger)> {
    let mut extra: Vec<(Trigger, Trigger)> = Vec::new();
    let mut owners: Vec<_> = active
        .iter()
        .filter_map(|entry| match entry.trigger {
            Trigger::Key(key, mods) => Some((entry.trigger, key, mods)),
            _ => None,
        })
        .collect();
    owners.sort_by_key(|(_, _, m)| {
        std::cmp::Reverse(u8::from(m.ctrl) + u8::from(m.alt) + u8::from(m.shift))
    });
    for (owner, key, mods) in owners {
        for (ctrl, shift) in [(false, true), (true, false), (true, true)] {
            // Ctrl+Alt is AltGr, which types characters on many keyboards.
            if ctrl && mods.alt && !mods.ctrl {
                continue;
            }
            let held = Modifiers {
                ctrl: mods.ctrl || ctrl,
                shift: mods.shift || shift,
                ..mods
            };
            let pressed = Trigger::Key(key, held);
            if wanted.iter().all(|entry| entry.trigger != pressed)
                && extra.iter().all(|(other, _)| *other != pressed)
            {
                extra.push((pressed, owner));
            }
        }
    }
    extra
}

fn register(hwnd: HWND, trigger: Trigger) -> bool {
    hotkey(trigger).is_some_and(|(id, mods, key)| unsafe {
        RegisterHotKey(hwnd, id, mods | MOD_NOREPEAT, key) != 0
    })
}

fn unregister(hwnd: HWND, trigger: Trigger) {
    if let Some((id, ..)) = hotkey(trigger) {
        unsafe { UnregisterHotKey(hwnd, id) };
    }
}

#[derive(Default)]
struct Hotkeys {
    wanted: Vec<Bind>,
    /// The ones Windows accepted, in the same order.
    active: Vec<Bind>,
    /// Accepted combinations with Shift or Ctrl held, and their shortcuts.
    /// One that another program has is left alone and isn't a conflict.
    moving: Vec<(Trigger, Trigger)>,
}

impl Hotkeys {
    /// Only the window's own thread can register its keys. Release old ones
    /// first, and try a busy one again each time.
    fn apply(&mut self, hwnd: HWND) {
        let holds =
            |list: &[Bind], entry: &Bind| list.iter().any(|other| other.trigger == entry.trigger);
        for (pressed, _) in self.moving.drain(..) {
            unregister(hwnd, pressed);
        }
        for entry in &self.active {
            if !holds(&self.wanted, entry) {
                unregister(hwnd, entry.trigger);
            }
        }
        let active = self
            .wanted
            .iter()
            .filter(|entry| holds(&self.active, entry) || register(hwnd, entry.trigger));
        self.active = active.copied().collect();
        self.moving = while_moving(&self.active, &self.wanted);
        self.moving.retain(|(pressed, _)| register(hwnd, *pressed));
    }

    /// None for a late message from a key that was released since.
    fn pressed(&self, id: usize) -> Option<&Bind> {
        let is = |trigger| hotkey(trigger).is_some_and(|(known, ..)| known as usize == id);
        let owner = self
            .moving
            .iter()
            .find(|(pressed, _)| is(*pressed))
            .map(|(_, owner)| *owner);
        self.active
            .iter()
            .find(|entry| owner.map_or_else(|| is(entry.trigger), |o| o == entry.trigger))
    }
}

#[derive(Default, Clone, PartialEq, Eq)]
struct Status {
    tip: String,
    paused: bool,
    active: bool,
    savable: bool,
    /// A full recording is running, or could start.
    recording: bool,
    recordable: bool,
    record_key: Option<String>,
    capturing: bool,
    screenshot_key: Option<String>,
    update: bool,
    key: Option<String>,
    mic: Option<bool>,
}

struct Context {
    tx: Sender<Input>,
    taskbar_created: u32,
    status: Arc<Mutex<Status>>,
    hotkeys: Arc<Mutex<Hotkeys>>,
    pending: Mutex<Option<overlay::Popup>>,
}

static CONTEXT: OnceLock<Context> = OnceLock::new();

pub struct Tray {
    instance: HANDLE,
    hwnd: HWND,
    status: Arc<Mutex<Status>>,
    hotkeys: Arc<Mutex<Hotkeys>>,
    buttons: Option<Buttons>,
    tx: Sender<Input>,
    thread: Option<JoinHandle<()>>,
}

impl Tray {
    pub fn start(tx: Sender<Input>, exit: bool, background: bool) -> Result<Option<Self>> {
        // Local namespace limits single-instance behavior to this login session.
        let instance = unsafe { CreateMutexW(null(), 0, w!("Local\\Reclip.Desktop.v1")) };
        let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if instance.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        if already_running || exit {
            unsafe {
                CloseHandle(instance);
            }
            if already_running && (!background || exit) {
                for _ in 0..30 {
                    unsafe {
                        let hwnd = FindWindowW(CLASS, null());
                        if !hwnd.is_null() {
                            let mut pid = 0;
                            GetWindowThreadProcessId(hwnd, &mut pid);
                            AllowSetForegroundWindow(pid);
                            PostMessageW(hwnd, if exit { EXIT } else { OPEN }, 0, 0);
                            return Ok(None);
                        }
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                bail!("Reclip is starting. Please try opening it again.");
            }
            return Ok(None);
        }

        let status = Arc::new(Mutex::new(Status {
            tip: "Reclip".into(),
            ..Default::default()
        }));
        let shared = status.clone();
        let hotkeys = Arc::new(Mutex::new(Hotkeys::default()));
        let (keys, sender) = (hotkeys.clone(), tx.clone());
        let (ready, receive) = sync_channel(1);
        let thread = thread::Builder::new()
            .name("taskbar".into())
            .spawn(move || {
                let _ = CONTEXT.set(Context {
                    tx: tx.clone(),
                    taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
                    status: shared,
                    hotkeys: keys,
                    pending: Mutex::default(),
                });
                let hwnd = match create_window() {
                    Ok(value) => value,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                unsafe {
                    update_icon(hwnd, NIM_ADD);
                    let _ = ready.send(Ok(hwnd as usize));
                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                let _ = tx.send(Input::Quit);
            })?;
        let hwnd = receive.recv().context("Cannot create the tray icon")?? as HWND;
        Ok(Some(Self {
            instance,
            hwnd,
            status,
            hotkeys,
            buttons: None,
            tx: sender,
            thread: Some(thread),
        }))
    }

    /// Hold the shortcuts only while there is something to save or record.
    /// Returns the ones another program already has.
    fn arm(&mut self, binds: &[Bind]) -> Vec<Trigger> {
        let (polled, keys): (Vec<_>, Vec<_>) = binds.iter().partition(|s| s.trigger.polled());
        let mut hotkeys = self.hotkeys.lock();
        if hotkeys.active != keys {
            hotkeys.wanted.clone_from(&keys);
            drop(hotkeys);
            unsafe { SendMessageW(self.hwnd, ARM_HOTKEYS, 0, 0) };
            hotkeys = self.hotkeys.lock();
        }
        let busy = keys
            .iter()
            .filter(|key| !hotkeys.active.contains(key))
            .map(|key| key.trigger)
            .collect();
        drop(hotkeys);
        if self.buttons.as_ref().map_or(&[][..], |b| &b.binds) != polled {
            self.buttons = None;
            if !polled.is_empty() {
                match Buttons::watch(polled, self.tx.clone()) {
                    Ok(buttons) => self.buttons = Some(buttons),
                    Err(error) => log::write(format_args!("Can't read buttons. {error}")),
                }
            }
        }
        busy
    }

    /// While the gallery is `listening` for a new shortcut, every key and
    /// button has to reach it instead.
    pub fn publish(
        &mut self,
        snapshot: &Snapshot,
        saves: usize,
        update: bool,
        listening: bool,
    ) -> Vec<Trigger> {
        let state = &snapshot.state;
        let savable = snapshot.buffered_ms > 0 && *state != State::Paused;
        let mic = (snapshot.settings.audio != Audio::Off).then_some(snapshot.settings.microphone);
        let active = matches!(state, State::Starting { .. } | State::Recording { .. });
        // A busy key is retried at the next publication. Never leave an old
        // key active after a change. Footage from an ended capture still
        // needs its keys.
        let recording = snapshot.recording.is_some();
        let mut armed = if (active || savable || recording) && !listening {
            snapshot.settings.binds()
        } else {
            Vec::new()
        };
        // Old footage can be saved, but there is no picture to take.
        armed.retain(|bind| active || bind.action != Action::Screenshot);
        let busy = self.arm(&armed);
        let key = |action| {
            armed
                .iter()
                .find(|bind| bind.action == action && !busy.contains(&bind.trigger))
                .map(|bind| bind.trigger.to_string())
        };
        let (save_key, record_key) = (key(Action::Save(None)), key(Action::Record));
        let screenshot_key = key(Action::Screenshot);
        let mut tip = match state {
            State::Suspended { game } => format!("Reclip · {game} minimized"),
            State::Paused => "Reclip · Paused".into(),
            State::Recording { game, .. } if recording => {
                format!("Reclip · Recording all of {game}")
            }
            State::Idle => "Reclip · Idle".into(),
            State::Starting { game } => format!("Reclip · Starting {game}"),
            State::Recording { game, .. } if !savable || snapshot.held => {
                format!("Reclip · Waiting for frames · {game}")
            }
            State::Recording { game, .. } => format!("Reclip · Recording {game}"),
            State::Error { message } => format!("Reclip · {message}"),
        };
        if active {
            tip.push_str(match (&snapshot.microphone, mic) {
                (_, None) => " · Audio off",
                (_, Some(false)) => " · Mic off",
                (MicStatus::Live, _) if snapshot.settings.talk_key.is_some() => " · Push to talk",
                (MicStatus::Live, _) => " · Mic live",
                (MicStatus::Unavailable(_), _) => " · Mic unavailable",
                _ => " · Mic starting",
            });
        }
        if savable && snapshot.held {
            tip.push_str(" · Last replay ready");
        }
        if saves >= MAX_PENDING_SAVES {
            tip.push_str(" · Saving two replays");
        } else if saves > 0 {
            tip.push_str(" · Saving");
        }
        if update {
            tip.push_str(" · Update available");
        }
        let status = Status {
            tip,
            mic,
            update,
            paused: matches!(state, State::Paused),
            active,
            savable: recording || (savable && saves < MAX_PENDING_SAVES),
            recording,
            recordable: recording || snapshot.can_record(),
            record_key,
            capturing: matches!(state, State::Recording { .. }),
            screenshot_key,
            key: save_key,
        };
        let mut old = self.status.lock();
        if *old != status {
            *old = status;
            drop(old);
            update_icon(self.hwnd, NIM_MODIFY);
        }
        busy
    }

    /// The taskbar thread owns the popup. Only the latest confirmation
    /// matters if Explorer is still processing a tray click.
    pub fn overlay(&self, source: (u64, u32), notice: Notice, gallery: Option<u32>) -> bool {
        let Some(context) = CONTEXT.get() else {
            return false;
        };
        if gallery.is_some_and(overlay::foreground) {
            return false;
        }
        let mut pending = context.pending.lock();
        *pending = Some(overlay::Popup { source, notice });
        if unsafe { PostMessageW(self.hwnd, SHOW_NOTICE, 0, 0) } == 0 {
            *pending = None;
            return false;
        }
        true
    }

    #[cfg(test)]
    pub fn held(&self) -> usize {
        self.hotkeys.lock().active.len()
    }

    pub fn notify(&self, text: &str, warning: bool) {
        balloon(self.hwnd, text, warning);
    }
}

fn balloon(hwnd: HWND, text: &str, warning: bool) {
    let mut data = icon(hwnd);
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO } | NIIF_NOSOUND;
    wide_text(&mut data.szInfoTitle, "Reclip");
    wide_text(&mut data.szInfo, text);
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &data);
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.buttons = None;
        unsafe {
            PostMessageW(self.hwnd, CLOSE, 0, 0);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        unsafe {
            CloseHandle(self.instance);
        }
    }
}

fn create_window() -> io::Result<HWND> {
    unsafe {
        let module = GetModuleHandleW(null());
        let class = WNDCLASSW {
            hInstance: module,
            lpszClassName: CLASS,
            lpfnWndProc: Some(window_proc),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(io::Error::last_os_error());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            w!("Reclip"),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(hwnd)
    }
}

fn wide_text(buffer: &mut [u16], text: &str) {
    let mut end = 0;
    for ch in text.chars() {
        if end + ch.len_utf16() >= buffer.len() {
            break;
        }
        ch.encode_utf16(&mut buffer[end..]);
        end += ch.len_utf16();
    }
    buffer[end] = 0;
}

fn icon(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

fn update_icon(hwnd: HWND, op: NOTIFY_ICON_MESSAGE) {
    let Some(context) = CONTEXT.get() else { return };
    let status = context.status.lock().clone();
    let mut data = icon(hwnd);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = ICON_CLICK;
    wide_text(&mut data.szTip, &status.tip);
    unsafe {
        let resource = if status.active { 2usize } else { 1usize };
        data.hIcon = LoadIconW(GetModuleHandleW(null()), resource as *const u16);
        if data.hIcon.is_null() {
            data.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
        }
        if Shell_NotifyIconW(op, &data) == 0 && op == NIM_MODIFY {
            Shell_NotifyIconW(NIM_ADD, &data);
        }
    }
}

fn menu(hwnd: HWND, context: &Context) {
    let status = context.status.lock().clone();
    unsafe {
        let popup = CreatePopupMenu();
        if popup.is_null() {
            return;
        }
        let mut point = POINT::default();
        GetCursorPos(&mut point);
        // Keep update notifications out of games. Clicking this item always
        // opens the gallery, where the user can choose to visit GitHub.
        let mut open = [0u16; 128];
        let label = if status.update {
            "Open Reclip\tUpdate available".into()
        } else {
            format!("Open Reclip\tv{}", reclip_core::VERSION)
        };
        wide_text(&mut open, &label);
        AppendMenuW(popup, MF_STRING, 1, open.as_ptr());
        let flags = if status.savable { MF_STRING } else { MF_GRAYED };
        let mut save = [0u16; 64];
        let with_key = |label: &str, key: &Option<String>| match key {
            Some(key) => format!("{label}\t{key}"),
            None => label.into(),
        };
        let label = if status.recording {
            "Add bookmark"
        } else {
            "Save replay"
        };
        wide_text(&mut save, &with_key(label, &status.key));
        AppendMenuW(popup, flags, 2, save.as_ptr());
        let flags = if status.recordable {
            MF_STRING
        } else {
            MF_GRAYED
        };
        let label = if status.recording {
            "Stop recording"
        } else {
            "Start recording"
        };
        wide_text(&mut save, &with_key(label, &status.record_key));
        AppendMenuW(popup, flags, 7, save.as_ptr());
        let flags = if status.capturing {
            MF_STRING
        } else {
            MF_GRAYED
        };
        wide_text(
            &mut save,
            &with_key("Take screenshot", &status.screenshot_key),
        );
        AppendMenuW(popup, flags, 8, save.as_ptr());
        let mic_flags = if status.mic.is_some() {
            MF_STRING
        } else {
            MF_GRAYED
        };
        AppendMenuW(
            popup,
            mic_flags,
            6,
            match status.mic {
                Some(true) => w!("Turn microphone off"),
                Some(false) => w!("Turn microphone on"),
                None => w!("Microphone (audio off)"),
            },
        );
        AppendMenuW(
            popup,
            MF_STRING,
            3,
            if status.paused {
                w!("Resume")
            } else {
                w!("Pause")
            },
        );
        AppendMenuW(popup, MF_STRING, 4, w!("Open clips folder"));
        AppendMenuW(popup, MF_SEPARATOR, 0, null());
        AppendMenuW(popup, MF_STRING, 5, w!("Quit Reclip"));
        SetForegroundWindow(hwnd);
        let action = TrackPopupMenu(
            popup,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            hwnd,
            null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(popup);
        let input = match action {
            1 => Input::Open,
            2 => Input::Command(Command::Save(None)),
            3 => Input::TogglePause,
            4 => Input::Folder,
            5 => Input::Quit,
            6 => Input::Command(Command::SetMicrophone(!status.mic.unwrap_or_default())),
            7 => Input::Command(Command::ToggleRecording),
            8 => Input::Command(Command::Screenshot),
            _ => return,
        };
        let _ = context.tx.send(input);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let Some(context) = CONTEXT.get() else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        let input = match msg {
            OPEN => Input::Open,
            EXIT | WM_CLOSE => Input::Quit,
            WM_HOTKEY => {
                let hotkeys = context.hotkeys.lock();
                match hotkeys.pressed(wp) {
                    Some(bind) => Input::Command(bind.action.command()),
                    None => return 0,
                }
            }
            ICON_CLICK => match lp as u32 {
                WM_LBUTTONUP | NIN_BALLOONUSERCLICK => Input::Open,
                WM_RBUTTONUP => {
                    menu(hwnd, context);
                    return 0;
                }
                _ => return 0,
            },
            ARM_HOTKEYS => {
                context.hotkeys.lock().apply(hwnd);
                return 0;
            }
            SHOW_NOTICE => {
                let pending = context.pending.lock().take();
                if let Some(popup) = pending
                    && !overlay::show(hwnd, &popup)
                {
                    balloon(hwnd, popup.notice.title(), false);
                }
                return 0;
            }
            CLOSE => {
                DestroyWindow(hwnd);
                return 0;
            }
            WM_DESTROY => {
                let mut hotkeys = context.hotkeys.lock();
                hotkeys.wanted.clear();
                hotkeys.apply(hwnd);
                drop(hotkeys);
                Shell_NotifyIconW(NIM_DELETE, &icon(hwnd));
                PostQuitMessage(0);
                return 0;
            }
            _ if msg != 0 && msg == context.taskbar_created => {
                update_icon(hwnd, NIM_ADD);
                return 0;
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        };
        let _ = context.tx.send(input);
        0
    }
}

pub fn show_error(error: &str) {
    let message: Vec<u16> = error.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            null_mut(),
            message.as_ptr(),
            w!("Reclip"),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reclip_core::Shortcut;
    use std::sync::mpsc::channel;

    #[test]
    fn tray_tooltips_preserve_utf16_boundaries_and_termination() {
        let mut buffer = [9u16; 5];
        wide_text(&mut buffer, "Hi 🕹");
        assert_eq!(&buffer[..4], &[72, 105, 32, 0]);
        wide_text(&mut buffer, "Hi🕹!");
        assert_eq!(String::from_utf16(&buffer[..4]).unwrap(), "Hi🕹");
        assert_eq!(buffer[4], 0);
    }

    fn entry(text: &str, seconds: Option<u32>) -> Shortcut {
        Shortcut {
            trigger: text.parse().unwrap(),
            seconds,
        }
    }

    fn binds(list: &[Shortcut]) -> Vec<Bind> {
        let settings = reclip_core::Settings {
            shortcuts: list.to_vec(),
            record_key: None,
            screenshot_key: None,
            ..Default::default()
        };
        settings.binds()
    }

    #[test]
    fn every_key_combination_has_its_own_registration() {
        let mut seen = std::collections::HashSet::new();
        for text in ["F8", "Alt+F8", "Ctrl+F8", "Shift+F8", "Ctrl+Alt+F8", "F9"] {
            let (id, mods, key) = hotkey(text.parse().unwrap()).unwrap();
            assert!(seen.insert(id) && (1..0xc000).contains(&id));
            assert_eq!(key, u32::from(if text == "F9" { VK_F9 } else { VK_F8 }));
            assert_eq!(mods & MOD_ALT != 0, text.contains("Alt"));
        }
        assert!(hotkey("Mouse 4".parse().unwrap()).is_none());
    }

    #[test]
    fn sprinting_or_crouching_finds_the_most_specific_shortcut() {
        let list = [
            entry("F8", None),
            entry("Shift+F8", Some(30)),
            entry("Alt+F9", None),
            entry("Ctrl+S", None),
        ];
        let list = binds(&list);
        let extra = while_moving(&list, &list);
        let owner = |text: &str| {
            let pressed: Trigger = text.parse().unwrap();
            let found = extra.iter().find(|(trigger, _)| *trigger == pressed);
            found.map(|(_, owner)| owner.to_string())
        };
        assert_eq!(owner("Ctrl+F8").as_deref(), Some("F8"));
        assert_eq!(owner("Ctrl+Shift+F8").as_deref(), Some("Shift+F8"));
        assert_eq!(owner("Alt+Shift+F9").as_deref(), Some("Alt+F9"));
        assert_eq!(owner("Ctrl+Shift+S").as_deref(), Some("Ctrl+S"));
        // A configured combination keeps its own meaning, even when busy.
        assert_eq!(owner("Shift+F8"), None);
        assert!(
            while_moving(&list[..1], &list)
                .iter()
                .all(|(pressed, _)| pressed.to_string() != "Shift+F8")
        );
        // Alt+F8 often belongs to another recorder, and Ctrl+Alt is AltGr.
        assert_eq!(owner("Alt+F8"), None);
        assert_eq!(owner("Ctrl+Alt+F9"), None);
        assert_eq!(extra.len(), 4);
    }

    #[test]
    #[ignore = "uses a real tray icon, F8, F9 and Alt+F9. Quit Reclip and free the keys first"]
    fn tray_hotkey_lifecycle() {
        let (tx, rx) = channel();
        let mut tray = Tray::start(tx.clone(), false, true)
            .unwrap()
            .expect("another Reclip instance is running");
        assert!(Tray::start(tx, false, true).unwrap().is_none());
        let active = State::Starting {
            game: "Test".into(),
        };
        let f8 = [entry("F8", None)];
        let f9 = [entry("F9", None)];
        let owned = |tray: &Tray, count: usize| tray.hotkeys.lock().active.len() == count;
        let publish = |tray: &mut Tray, state: &State, keys: &[Shortcut], savable, saves| {
            let mut snapshot = Snapshot {
                state: state.clone(),
                buffered_ms: u64::from(savable),
                ..Default::default()
            };
            snapshot.settings.shortcuts = keys.to_vec();
            snapshot.settings.record_key = None;
            snapshot.settings.screenshot_key = None;
            tray.publish(&snapshot, saves, saves == 1, false)
        };
        // Another program's claim on this thread, by an ID of its own.
        let claim = |id, vk: VIRTUAL_KEY| unsafe {
            RegisterHotKey(null_mut(), id, MOD_NOREPEAT, u32::from(vk)) != 0
        };
        let release = |id| assert_ne!(unsafe { UnregisterHotKey(null_mut(), id) }, 0);
        // Exercise this process's own hidden window without synthesizing a
        // system keypress or sending input to the foreground app.
        let press = |tray: &Tray, text: &str| {
            let (id, ..) = hotkey(text.parse().unwrap()).unwrap();
            unsafe { SendMessageW(tray.hwnd, WM_HOTKEY, id as usize, 0) };
            match rx.try_recv() {
                Ok(Input::Command(Command::Save(seconds))) => Some(seconds),
                Ok(Input::Command(Command::ToggleRecording)) => Some(Some(0)),
                Ok(Input::Command(Command::Screenshot)) => Some(Some(1)),
                Err(_) => None,
                Ok(_) => panic!("unexpected input"),
            }
        };

        assert!(publish(&mut tray, &State::Idle, &f8, false, 0).is_empty());
        assert!(owned(&tray, 0));
        let mut audio = Snapshot {
            state: active.clone(),
            microphone: MicStatus::Live,
            ..Default::default()
        };
        audio.settings.record_key = None;
        audio.settings.screenshot_key = None;
        tray.publish(&audio, 0, false, false);
        assert!(tray.status.lock().tip.contains("Mic live"));
        audio.settings.talk_key = Some("V".parse().unwrap());
        tray.publish(&audio, 0, false, false);
        assert!(tray.status.lock().tip.contains("Push to talk"));
        assert_eq!(tray.status.lock().mic, Some(true));
        audio.settings.microphone = false;
        tray.publish(&audio, 0, false, false);
        assert_eq!(tray.status.lock().mic, Some(false));
        audio.settings.audio = Audio::Off;
        tray.publish(&audio, 0, false, false);
        assert_eq!(tray.status.lock().mic, None);
        // Choosing a new shortcut frees the current one until it is done.
        assert!(owned(&tray, 1));
        tray.publish(&audio, 0, false, true);
        assert!(owned(&tray, 0) && claim(2, VK_F8));
        release(2);
        tray.publish(&Snapshot::default(), 0, false, false);

        assert!(claim(2, VK_F8));
        assert_eq!(publish(&mut tray, &active, &f8, false, 0), [Trigger::F8]);
        assert_eq!(tray.status.lock().key, None);
        release(2);
        assert!(publish(&mut tray, &active, &f8, true, 1).is_empty());
        assert_eq!(tray.status.lock().key.as_deref(), Some("F8"));
        assert!(tray.status.lock().tip.contains("Update available"));
        assert!(tray.status.lock().savable);
        publish(&mut tray, &active, &f8, true, 2);
        assert!(!tray.status.lock().savable);
        assert!(!tray.status.lock().tip.contains("Update available"));
        publish(&mut tray, &active, &f8, true, 0);
        assert!(tray.status.lock().savable);
        assert!(!claim(2, VK_F8));
        assert_eq!(press(&tray, "F8"), Some(None));
        assert_eq!(press(&tray, "Shift+F8"), Some(None));
        assert_eq!(press(&tray, "Ctrl+Shift+F8"), Some(None));

        // Changing the key releases the old one and ignores its late presses.
        assert!(publish(&mut tray, &active, &f9, true, 0).is_empty());
        assert!(claim(2, VK_F8) && !claim(3, VK_F9));
        assert_eq!(press(&tray, "F8"), None);
        assert_eq!(press(&tray, "Shift+F8"), None);
        assert_eq!(press(&tray, "F9"), Some(None));

        // Several at once. A busy one doesn't affect the others.
        let several = [
            entry("F8", None),
            entry("F9", Some(30)),
            entry("Alt+F9", None),
            entry("Mouse 5", Some(15)),
        ];
        let busy = publish(&mut tray, &active, &several, true, 0);
        assert_eq!(busy, [Trigger::F8]);
        assert_eq!(tray.status.lock().key.as_deref(), Some("Alt+F9"));
        assert!(owned(&tray, 2) && tray.buttons.is_some());
        assert_eq!(press(&tray, "F8"), None);
        assert_eq!(press(&tray, "F9"), Some(Some(30)));
        assert_eq!(press(&tray, "Alt+F9"), Some(None));
        release(2);
        assert!(publish(&mut tray, &active, &several, true, 0).is_empty());
        assert_eq!(press(&tray, "F8"), Some(None));
        // A new length keeps the key.
        assert!(publish(&mut tray, &active, &[entry("F9", Some(60))], true, 0).is_empty());
        assert!(owned(&tray, 1) && tray.buttons.is_none());
        assert_eq!(press(&tray, "F9"), Some(Some(60)));
        assert_eq!(press(&tray, "Shift+F9"), Some(Some(60)));
        assert!(claim(2, VK_F8));
        release(2);
        publish(&mut tray, &active, &[], true, 0);
        assert!(owned(&tray, 0) && claim(3, VK_F9));
        release(3);

        // The key stays armed while a minimized game's footage can be saved.
        let minimized = State::Suspended {
            game: "Test".into(),
        };
        publish(&mut tray, &minimized, &f8, true, 0);
        assert!(owned(&tray, 1) && tray.status.lock().savable);
        publish(&mut tray, &minimized, &f8, false, 0);
        assert!(owned(&tray, 0));
        publish(&mut tray, &active, &f8, true, 0);
        assert!(owned(&tray, 1));
        publish(&mut tray, &State::Paused, &f8, false, 0);
        assert!(owned(&tray, 0) && claim(2, VK_F8));
        release(2);
        publish(&mut tray, &active, &f8, true, 0);
        assert!(owned(&tray, 1));
        publish(&mut tray, &State::Idle, &f8, false, 1);
        assert!(owned(&tray, 0));

        // A recording has its own key, which also works while minimized.
        let mut full = Snapshot {
            state: active,
            ..Default::default()
        };
        full.settings.record_key = Some("Alt+F9".parse().unwrap());
        full.settings.screenshot_key = None;
        assert!(tray.publish(&full, 0, false, false).is_empty());
        assert!(owned(&tray, 2) && !tray.status.lock().recording);
        assert_eq!(press(&tray, "Alt+F9"), Some(Some(0)));
        full.state = minimized;
        full.recording = Some(Default::default());
        tray.publish(&full, 0, false, false);
        assert!(owned(&tray, 2) && tray.status.lock().recording);
        assert_eq!(tray.status.lock().record_key.as_deref(), Some("Alt+F9"));
        assert_eq!(press(&tray, "Alt+F9"), Some(Some(0)));

        // A screenshot needs a game that is being captured, not old footage.
        full.settings.screenshot_key = Some("F9".parse().unwrap());
        tray.publish(&full, 0, false, false);
        assert!(owned(&tray, 2) && !tray.status.lock().capturing);
        assert_eq!(press(&tray, "F9"), None);
        full.state = State::Starting {
            game: "Test".into(),
        };
        tray.publish(&full, 0, false, false);
        assert_eq!(press(&tray, "F9"), Some(Some(1)));
        let status = tray.status.lock().clone();
        assert_eq!(status.screenshot_key.as_deref(), Some("F9"));
    }
}
