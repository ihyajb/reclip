//! Keep an active game across alt-tab. Switching between known games follows
//! the foreground game. An explicit manual selection always wins until closed.
use reclip_core::{GameWindow, Settings};

#[derive(Default)]
pub struct Desktop {
    pub windows: Vec<GameWindow>,
    /// Open on another virtual desktop. Only a window picked by hand waits
    /// there. The picker and automatic detection leave these out.
    pub elsewhere: Vec<GameWindow>,
    /// Handles with no picture to record, including the ones elsewhere.
    pub minimized: Vec<u64>,
    /// Text consoles, such as the log a mod loader opens. Windows says they
    /// belong to the game, but only a window picked by hand records one.
    pub consoles: Vec<u64>,
    /// Java's desktop windows, such as the Minecraft server or an old launcher.
    /// Their titles can look like the game's, so titles don't count for them.
    pub forms: Vec<u64>,
    pub foreground: u64,
}

pub fn same(a: &GameWindow, b: &GameWindow) -> bool {
    (a.hwnd, a.pid) == (b.hwnd, b.pid) && a.exe.eq_ignore_ascii_case(&b.exe)
}

pub fn label(window: &GameWindow, settings: &Settings) -> String {
    reclip_core::window_label(&settings.game_names, &window.exe, &window.title).to_owned()
}

impl Desktop {
    pub fn find(&self, window: &GameWindow) -> Option<&GameWindow> {
        self.windows
            .iter()
            .chain(&self.elsewhere)
            .find(|w| same(w, window))
    }

    pub fn choose<'a>(
        &'a self,
        settings: &Settings,
        paused: bool,
        manual: Option<&GameWindow>,
        current: Option<&GameWindow>,
    ) -> Option<&'a GameWindow> {
        if paused {
            return None;
        }
        if let Some(manual) = manual {
            return self.find(manual);
        }
        if !settings.auto {
            return None;
        }
        let listed = reclip_core::window_lookup(&settings.games);
        let counts = |w: &GameWindow| {
            let form = self.forms.contains(&w.hwnd);
            listed(&w.exe, if form { "" } else { &w.title })
        };
        // A game can change its title while it runs. The one it was recognized
        // by still counts.
        let known = |w: &&GameWindow| {
            !self.consoles.contains(&w.hwnd)
                && (counts(w) || current.is_some_and(|c| same(c, w) && counts(c)))
        };
        let mut candidates = self.windows.iter().filter(known);
        let mut visible = candidates
            .clone()
            .filter(|w| !self.minimized.contains(&w.hwnd));
        visible
            .clone()
            .find(|w| w.hwnd == self.foreground)
            .or_else(|| current.and_then(|target| visible.clone().find(|w| same(target, w))))
            .or_else(|| visible.next())
            .or_else(|| candidates.next())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_chooses_the_running_build() {
        let desktop = Desktop {
            windows: vec![
                window(1, "FiveM.exe"),
                window(2, "FiveM_b3258_GTAProcess.exe"),
            ],
            ..Default::default()
        };
        let settings = Settings::default();
        let chosen = desktop.choose(&settings, false, None, None).unwrap();
        assert_eq!(
            (chosen.hwnd, label(chosen, &settings).as_str()),
            (2, "FiveM")
        );
    }

    #[test]
    fn a_mod_console_is_never_mistaken_for_the_game() {
        let console = window(1, "Lethal Company.exe");
        let game = GameWindow {
            hwnd: 2,
            ..console.clone()
        };
        let mut desktop = Desktop {
            windows: vec![console.clone()],
            consoles: vec![console.hwnd],
            foreground: console.hwnd,
            ..Default::default()
        };
        let settings = Settings::default();
        // The console opens first and can have focus.
        assert_eq!(desktop.choose(&settings, false, None, None), None);
        desktop.windows.push(game.clone());
        assert_eq!(desktop.choose(&settings, false, None, None), Some(&game));
        assert_eq!(
            desktop.choose(&settings, false, Some(&console), None),
            Some(&console)
        );
    }

    #[test]
    fn minecraft_is_found_by_title_and_kept_when_the_title_changes() {
        let titled = |hwnd, title: &str| GameWindow {
            title: title.into(),
            ..window(hwnd, "javaw.exe")
        };
        let settings = Settings::default();
        let mut desktop = Desktop {
            windows: vec![titled(1, "Some editor"), titled(2, "Minecraft server")],
            forms: vec![1, 2],
            foreground: 2,
            ..Default::default()
        };
        assert_eq!(desktop.choose(&settings, false, None, None), None);
        let game = titled(3, "Minecraft 1.21.4");
        desktop.windows.push(game.clone());
        let chosen = desktop.choose(&settings, false, None, None).unwrap();
        assert_eq!(
            (chosen, label(chosen, &settings).as_str()),
            (&game, "Minecraft")
        );
        desktop.windows[2].title = "My modpack".into();
        let chosen = desktop.choose(&settings, false, None, Some(&game));
        assert_eq!(chosen.map(|w| w.hwnd), Some(3));
        assert_eq!(desktop.choose(&settings, false, None, None), None);
        // A window recorded by hand gets no such benefit after Stop.
        let editor = desktop.windows[0].clone();
        assert_eq!(desktop.choose(&settings, false, None, Some(&editor)), None);
        // Removing the entry stops it.
        let mut removed = settings;
        removed.games.retain(|entry| !entry.starts_with("java"));
        assert_eq!(desktop.choose(&removed, false, None, Some(&game)), None);
    }

    fn window(hwnd: u64, exe: &str) -> GameWindow {
        GameWindow {
            hwnd,
            pid: hwnd as u32 + 10,
            title: format!("window {hwnd}"),
            exe: exe.into(),
        }
    }

    #[test]
    fn filenames_use_stable_game_names_and_never_private_window_titles() {
        let mut settings = Settings::default();
        assert_eq!(label(&window(1, "Cs2.Exe"), &settings), "Counter-Strike 2");
        let game = window(1, "New game.EXE");
        assert_eq!(label(&game, &settings), "New game");
        // Only a name the user added replaces the filename.
        let names = &mut settings.game_names;
        names.insert("new game.exe".into(), "Newer Game".into());
        assert_eq!(label(&game, &settings), "Newer Game");
    }

    #[test]
    fn manual_resume_requires_the_same_process_and_window_even_with_auto_off() {
        let selected = window(7, "custom.exe");
        let settings = Settings {
            auto: false,
            ..Settings::default()
        };
        let mut desktop = Desktop {
            windows: vec![selected.clone()],
            ..Default::default()
        };
        assert!(
            desktop
                .choose(&settings, true, Some(&selected), None)
                .is_none()
        );
        assert_eq!(
            desktop.choose(&settings, false, Some(&selected), None),
            Some(&selected)
        );
        desktop.windows[0].pid += 1;
        assert!(
            desktop
                .choose(&settings, false, Some(&selected), None)
                .is_none()
        );
    }

    #[test]
    fn only_a_pinned_window_waits_on_another_virtual_desktop() {
        let game = window(2, "cs2.exe");
        let desktop = Desktop {
            elsewhere: vec![game.clone()],
            minimized: vec![game.hwnd],
            ..Default::default()
        };
        let settings = Settings::default();
        assert_eq!(
            desktop.choose(&settings, false, Some(&game), None),
            Some(&game)
        );
        assert!(
            desktop
                .choose(&settings, false, None, Some(&game))
                .is_none()
        );
    }

    #[test]
    fn exact_matching_alt_tab_and_manual_priority() {
        let other = window(1, "not-cs2.exe");
        let a = window(2, "CS2.EXE");
        let b = window(3, "RocketLeague.exe");
        let mut desktop = Desktop {
            foreground: 1,
            windows: vec![other.clone(), a.clone(), b.clone()],
            ..Default::default()
        };
        let mut pref = Settings::default();
        assert_eq!(desktop.choose(&pref, false, None, None), Some(&a));
        assert_eq!(desktop.choose(&pref, false, None, Some(&b)), Some(&b));
        desktop.foreground = 2;
        assert_eq!(desktop.choose(&pref, false, None, Some(&b)), Some(&a));
        assert_eq!(
            desktop.choose(&pref, false, Some(&other), Some(&b)),
            Some(&other)
        );
        assert!(desktop.choose(&pref, true, Some(&other), None).is_none());
        desktop.minimized.push(a.hwnd);
        assert_eq!(desktop.choose(&pref, false, None, Some(&a)), Some(&b));
        assert_eq!(desktop.choose(&pref, false, Some(&a), None), Some(&a));
        desktop.minimized.push(b.hwnd);
        assert_eq!(desktop.choose(&pref, false, None, None), Some(&a));
        pref.auto = false;
        assert!(desktop.choose(&pref, false, None, Some(&a)).is_none());
        assert_eq!(desktop.choose(&pref, false, Some(&b), None), Some(&b));
        desktop.windows[2].pid += 1;
        assert!(desktop.find(&b).is_none());
    }
}
