use std::{collections::HashMap, io, mem::size_of};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM, RECT},
    Graphics::Dwm::{DWM_CLOAKED_SHELL, DWMWA_CLOAKED, DwmGetWindowAttribute},
    System::Diagnostics::ToolHelp::*,
    UI::WindowsAndMessaging::*,
};

use crate::{apps::Process, selection::Desktop};
use reclip_core::GameWindow;

struct Inventory {
    processes: HashMap<u32, String>,
    windows: Vec<GameWindow>,
    elsewhere: Vec<GameWindow>,
    minimized: Vec<u64>,
    consoles: Vec<u64>,
    forms: Vec<u64>,
}

fn cloaked(hwnd: HWND) -> u32 {
    let mut cloaked = 0u32;
    // SAFETY: The attribute is a DWORD. A stale HWND leaves it at zero.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
    }
    cloaked
}

/// A window that is being restored is no longer minimized, but for a moment it
/// is still where Windows keeps minimized ones, without a size. It must not
/// look closed.
fn parked(hwnd: HWND) -> bool {
    let mut place = RECT::default();
    // SAFETY: Only writes the rectangle, and leaves it empty for a stale HWND.
    unsafe { GetWindowRect(hwnd, &mut place) != 0 && (place.left, place.top) == (-32000, -32000) }
}

/// The shell also hides the frames of closed and suspended Store apps, so
/// those can't tell a closed app from one on another virtual desktop.
fn store_app(class: &str) -> bool {
    ["ApplicationFrameWindow", "Windows.UI.Core.CoreWindow"].contains(&class)
}

fn class_name(hwnd: HWND) -> String {
    let mut class = [0u16; 64];
    // SAFETY: The buffer outlives the call. A stale HWND returns zero.
    let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    String::from_utf16_lossy(&class[..len.max(0) as usize])
}

fn process_names(filter: Option<&[String]>) -> io::Result<HashMap<u32, String>> {
    // Only the open window picker needs unrelated application titles.
    let matches = filter.map(reclip_core::program_lookup);
    let mut names = HashMap::new();
    each_process(|process| {
        if matches.as_ref().is_none_or(|accepts| accepts(&process.exe)) {
            names.insert(process.pid, process.exe);
        }
    })?;
    Ok(names)
}

/// Everything running now, to follow which process started another.
pub fn processes() -> io::Result<Vec<Process>> {
    let mut list = Vec::with_capacity(512);
    each_process(|process| list.push(process))?;
    Ok(list)
}

fn each_process(mut visit: impl FnMut(Process)) -> io::Result<()> {
    // A single snapshot avoids opening process handles to games.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot, &mut entry) == 0 {
            let error = io::Error::last_os_error();
            CloseHandle(snapshot);
            return Err(error);
        }
        loop {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            visit(Process {
                pid: entry.th32ProcessID,
                parent: entry.th32ParentProcessID,
                exe: String::from_utf16_lossy(&entry.szExeFile[..len]),
            });
            if Process32NextW(snapshot, &mut entry) == 0 {
                break;
            }
        }
        CloseHandle(snapshot);
        Ok(())
    }
}

unsafe extern "system" fn collect(hwnd: HWND, context: LPARAM) -> i32 {
    // EnumWindows is synchronous. context points to inventory until it returns.
    unsafe {
        let inventory = &mut *(context as *mut Inventory);
        if IsWindowVisible(hwnd) == 0
            || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
        {
            return 1;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let Some(exe) = inventory.processes.get(&pid) else {
            return 1;
        };
        if pid == std::process::id()
            || exe.eq_ignore_ascii_case("reclip.exe")
            || exe.eq_ignore_ascii_case("reclip-gallery.exe")
        {
            return 1;
        }
        let mut title = [0u16; 512];
        let len = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
        if len <= 0 {
            return 1;
        }
        let mut bounds = RECT::default();
        let minimized = IsIconic(hwnd) != 0 || parked(hwnd);
        if !minimized
            && (GetClientRect(hwnd, &mut bounds) == 0 || bounds.right < 160 || bounds.bottom < 90)
        {
            return 1;
        }
        let class = class_name(hwnd);
        let cloaked = cloaked(hwnd);
        if cloaked != 0 && (cloaked != DWM_CLOAKED_SHELL || store_app(&class)) {
            return 1;
        }
        if class == "ConsoleWindowClass" {
            inventory.consoles.push(hwnd as u64);
        } else if class.starts_with("SunAwt") {
            inventory.forms.push(hwnd as u64);
        }
        if minimized || cloaked != 0 {
            inventory.minimized.push(hwnd as u64);
        }
        let list = if cloaked == 0 {
            &mut inventory.windows
        } else {
            &mut inventory.elsewhere
        };
        list.push(GameWindow {
            hwnd: hwnd as u64,
            pid,
            title: String::from_utf16_lossy(&title[..len as usize]),
            exe: exe.clone(),
        });
        1
    }
}

pub fn desktop(filter: Option<&[String]>) -> io::Result<Desktop> {
    let processes = process_names(filter)?;
    if filter.is_some() && processes.is_empty() {
        // The controller still needs the foreground for its cheap change
        // check, but no window can match this set of executables.
        return Ok(Desktop {
            foreground: unsafe { GetForegroundWindow() as u64 },
            ..Default::default()
        });
    }
    let mut inventory = Inventory {
        processes,
        windows: Vec::new(),
        elsewhere: Vec::new(),
        minimized: Vec::new(),
        consoles: Vec::new(),
        forms: Vec::new(),
    };
    unsafe {
        if EnumWindows(Some(collect), (&raw mut inventory) as LPARAM) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Desktop {
            windows: inventory.windows,
            elsewhere: inventory.elsewhere,
            minimized: inventory.minimized,
            consoles: inventory.consoles,
            forms: inventory.forms,
            foreground: GetForegroundWindow() as u64,
        })
    }
}

pub fn unchanged(foreground: u64, target: Option<(&GameWindow, bool)>) -> bool {
    unsafe {
        if GetForegroundWindow() as u64 != foreground {
            return false;
        }
        if let Some((window, minimized)) = target {
            let hwnd = window.hwnd as HWND;
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            return pid == window.pid
                && IsWindowVisible(hwnd) != 0
                && (IsIconic(hwnd) != 0 || cloaked(hwnd) != 0) == minimized;
        }
    }
    true
}

pub fn focus_gallery(pid: u32) {
    unsafe extern "system" fn focus(hwnd: HWND, target: LPARAM) -> i32 {
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == target as u32
                && IsWindowVisible(hwnd) != 0
                && GetWindow(hwnd, GW_OWNER).is_null()
            {
                if IsIconic(hwnd) != 0 {
                    ShowWindowAsync(hwnd, SW_RESTORE);
                }
                SetForegroundWindow(hwnd);
                return 0;
            }
            1
        }
    }
    unsafe {
        EnumWindows(Some(focus), pid as LPARAM);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::core::w;

    /// The other half of the test below. It stands in for a modded game.
    #[test]
    #[ignore = "helper process for a_shared_program_records_its_game_and_not_its_console"]
    fn modded_game() {
        use windows_sys::Win32::System::Console::{AllocConsole, FreeConsole, SetConsoleTitleW};
        if std::env::var_os("RECLIP_TEST_GAME").is_none() {
            return;
        }
        // SAFETY: The class is a system class and this thread owns the window.
        unsafe {
            FreeConsole();
            assert_ne!(AllocConsole(), 0);
            SetConsoleTitleW(w!("Minecraft mod log"));
            let hwnd = CreateWindowExW(
                0,
                w!("STATIC"),
                w!("Minecraft 1.0 Reclip test"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                640,
                480,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while std::time::Instant::now() < end {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }

    #[test]
    #[ignore = "opens a window and a classic console on an interactive test desktop"]
    fn a_shared_program_records_its_game_and_not_its_console() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("javaw.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let mut game = std::process::Command::new(&exe)
            .args(["modded_game", "--ignored"])
            .env("RECLIP_TEST_GAME", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let settings = reclip_core::Settings::default();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let mut found = None;
        while found.is_none() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let mut desktop = desktop(Some(&settings.games)).unwrap();
            desktop.windows.retain(|w| w.pid == game.id());
            if desktop.windows.len() == 2 {
                found = Some(desktop);
            }
        }
        let _ = game.kill();
        let _ = game.wait();
        let mut desktop = found.expect("Both windows should belong to the program");
        let console = desktop.windows.iter().find(|w| w.title.contains("log"));
        let console = console.unwrap().hwnd;
        assert_eq!(desktop.consoles, [console]);
        desktop.foreground = console;
        let chosen = desktop.choose(&settings, false, None, None).unwrap();
        assert_eq!(chosen.title, "Minecraft 1.0 Reclip test");
        assert_eq!(crate::selection::label(chosen, &settings), "Minecraft");
    }

    #[test]
    #[ignore = "opens a window on an interactive test desktop"]
    fn restore_invalidates_cached_window() {
        // SAFETY: The class is a system class, the HWND is owned by this
        // thread, and each test reads the current foreground just before use.
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                w!("STATIC"),
                w!("Reclip visibility test"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                640,
                480,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            let mut game = GameWindow {
                hwnd: hwnd as u64,
                pid: std::process::id(),
                title: String::new(),
                exe: String::new(),
            };
            let cached = |window: &GameWindow, minimized| {
                unchanged(GetForegroundWindow() as u64, Some((window, minimized)))
            };
            assert!(cached(&game, false));
            assert!(!cached(&game, true));
            ShowWindow(hwnd, SW_MINIMIZE);
            assert!(cached(&game, true));
            assert!(!cached(&game, false));
            ShowWindow(hwnd, SW_RESTORE);
            assert!(cached(&game, false));
            assert!(!cached(&game, true));
            game.pid += 1;
            assert!(!cached(&game, false));
            game.pid -= 1;
            DestroyWindow(hwnd);
            assert!(!cached(&game, false));
        }
    }
}
