#![cfg_attr(windows, windows_subsystem = "windows")]

mod appearance;
mod audio;
#[cfg(windows)]
mod clipboard;
mod clips;
mod collection;
mod days;
mod delete;
mod editor;
mod export;
mod filters;
mod fullscreen;
mod grid;
mod hover;
mod keybinds;
mod organize;
mod panels;
mod picks;
mod presets;
mod preview_cache;
mod search_box;
mod settings;
mod sliders;
mod storage;
mod text_input;
mod theme;
mod timeline;
mod titlebar;
mod updates;
mod views;
mod waveforms;
mod workers;

use std::{collections::HashMap, ops::Range, path::PathBuf, rc::Rc, time::Duration};

use async_channel::{Receiver, Sender};
use gpui::{
    App, Bounds, Context, FocusHandle, ScrollHandle, ScrollStrategy, Task, TitlebarOptions,
    UniformListScrollHandle, Window, WindowBounds, WindowOptions, prelude::*, px, size,
};
use reclip_core::{
    Command, Snapshot,
    icons::GameIcon,
    library::{self, Clip},
};
use reclip_media::{ExportOptions, Quality};

use collection::{Collection, Filter};
use editor::Editor;
use export::ActiveExport;
use sliders::Drag;
use text_input::TextInput;
use workers::{Picture, Previews, Request};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Recorder,
    Audio,
    Games,
    Windows,
    Keybinds,
    Appearance,
    Updates,
    Update,
    Export,
    Balance,
    Delete,
    Filters,
    Rename,
    Storage,
}

struct Toast {
    message: String,
    file: Option<PathBuf>,
    error: bool,
    _timeout: Task<()>,
}

#[derive(Default)]
struct ClipList {
    rows: Range<usize>,
    scroll: UniformListScrollHandle,
}

/// The main collection has headings between its rows, so it isn't a GPUI list.
#[derive(Default)]
struct Library {
    rows: Range<usize>,
    scroll: ScrollHandle,
    layout: Rc<days::Layout>,
}

struct Gallery {
    platform: Rc<dyn gpui::Platform>,
    focus: FocusHandle,
    panel_focus: FocusHandle,
    panel: Option<Panel>,
    snapshot: Snapshot,
    connected: bool,
    commands: Sender<Command>,
    clips: Collection,
    filter: Filter,
    search: gpui::Entity<TextInput>,
    typing: Option<Task<()>>,
    rename_input: gpui::Entity<TextInput>,
    rename: Option<organize::Rename>,
    saving_library: bool,
    favorites: organize::Favorites,
    storage: storage::Storage,
    appearance: appearance::Appearance,
    hover: hover::Hover,
    game_filters: UniformListScrollHandle,
    date_filters: UniformListScrollHandle,
    library: Library,
    icons: HashMap<String, (GameIcon, Picture)>,
    browse: grid::Browse,
    picks: picks::Picks,
    drafts: Vec<(Clip, editor::Draft)>,
    sidebar: ClipList,
    games_scroll: UniformListScrollHandle,
    game_input: gpui::Entity<TextInput>,
    naming: Option<panels::Naming>,
    name_input: gpui::Entity<TextInput>,
    missing_games: bool,
    windows_scroll: UniformListScrollHandle,
    list_filter: gpui::Entity<TextInput>,
    sidebar_visible: bool,
    library_error: Option<String>,
    previews: Previews,
    waveforms: waveforms::Waveforms,
    scanning: bool,
    refresh_queued: bool,
    #[cfg(windows)]
    checking: bool,
    #[cfg(windows)]
    copying: bool,
    editor: Option<Editor>,
    fullscreen: Option<fullscreen::Fullscreen>,
    drag: Option<Drag>,
    buffer_preview: Option<u32>,
    bitrate_preview: Option<u32>,
    listening: Option<keybinds::Listening>,
    audio: audio::AudioPanel,
    volume: f32,
    muted: bool,
    export_options: ExportOptions,
    encoders: presets::Encoders,
    exporting: Option<ActiveExport>,
    deletion: Option<delete::Deletion>,
    update: Option<updates::Request>,
    close_when_idle: bool,
    toast: Option<Toast>,
}

fn folder_error(err: std::io::Error) -> String {
    match err.kind() {
        std::io::ErrorKind::PermissionDenied => {
            "Access denied. Choose a clips folder you can read and write to.".into()
        }
        std::io::ErrorKind::NotFound => {
            "Clips folder missing. Reconnect the drive or choose another folder.".into()
        }
        _ => format!("Can't read the clips folder. {err}"),
    }
}

impl Gallery {
    fn new(
        updates: Receiver<workers::Update>,
        commands: Sender<Command>,
        mut previews: Previews,
        platform: Rc<dyn gpui::Platform>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // A live list can remove its focused button, such as after removing
        // a known game. Keep Escape and keyboard shortcuts available.
        cx.on_focus_lost(window, |app, window, cx| {
            if app.panel.is_some() {
                window.focus(&app.panel_focus, cx);
            } else {
                window.focus(&app.focus, cx);
            }
        })
        .detach();
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            view.update(cx, Self::may_close).unwrap_or(true)
        });
        previews.set_foreground(window.is_window_active());
        cx.observe_window_activation(window, |app, window, cx| {
            app.previews.set_foreground(window.is_window_active());
            if !window.is_window_active() {
                app.stop_hover(cx);
                app.stop_listening(cx);
            }
        })
        .detach();
        cx.observe_window_visibility(window, |app, visibility, _, cx| {
            let visible = visibility.is_visible();
            if !visible {
                app.stop_hover(cx);
                app.pause_playback();
            }
            app.sync_preview_visibility(visible, cx);
            app.set_export_clock(visible, cx);
            if app.panel == Some(Panel::Audio) {
                app.audio.levels = Default::default();
                app.send(Command::WatchAudio(visible), cx);
                if visible && app.audio.choosing == Some(audio::Picker::App) {
                    app.send(Command::ListApps, cx);
                }
            }
            if app.panel == Some(Panel::Windows) {
                app.send(Command::WatchWindows(visible), cx);
            }
            cx.notify();
        })
        .detach();
        cx.spawn(async move |view, cx| {
            while let Ok(state) = updates.recv().await {
                if view
                    .update(cx, |app, cx| match state {
                        workers::Update::State(state) => app.receive(*state, cx),
                        workers::Update::Levels(levels) => {
                            if app.panel == Some(Panel::Audio) {
                                app.audio.levels = levels;
                                cx.notify();
                            }
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            // The recorder closed its end of the pipe. Don't leave an orphan
            // editor around, but allow a pending file operation to finish.
            let _ = view.update(cx, |app, cx| {
                app.connected = false;
                app.sync_preview_visibility(false, cx);
                if app.exporting.is_some() || app.deleting() || app.saving_library {
                    app.close_when_idle = true;
                } else {
                    cx.quit();
                }
            });
        })
        .detach();
        let images = previews.results.clone();
        cx.spawn(async move |view, cx| {
            while let Ok(result) = images.recv().await {
                if view
                    .update(cx, |app, cx| {
                        app.previews
                            .accept(result, |image| cx.drop_image(image, None));
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
        Self {
            platform,
            focus,
            panel_focus: cx.focus_handle(),
            panel: None,
            snapshot: Snapshot::default(),
            connected: false,
            commands,
            clips: Collection::default(),
            filter: Filter::default(),
            search: Self::search_field(window, cx),
            typing: None,
            rename_input: Self::rename_field(window, cx),
            rename: None,
            saving_library: false,
            favorites: Default::default(),
            storage: Self::storage_field(window, cx),
            appearance: Self::color_field(window, cx),
            hover: Default::default(),
            game_filters: UniformListScrollHandle::new(),
            date_filters: UniformListScrollHandle::new(),
            library: Library::default(),
            icons: HashMap::new(),
            browse: grid::Browse::default(),
            picks: Default::default(),
            drafts: vec![],
            sidebar: ClipList::default(),
            games_scroll: UniformListScrollHandle::new(),
            game_input: Self::game_field(window, cx),
            naming: None,
            name_input: Self::name_field(window, cx),
            missing_games: false,
            windows_scroll: UniformListScrollHandle::new(),
            list_filter: Self::list_filter_field(window, cx),
            sidebar_visible: false,
            library_error: None,
            waveforms: waveforms::Waveforms::new(previews.disk.clone()),
            previews,
            scanning: false,
            refresh_queued: false,
            #[cfg(windows)]
            checking: false,
            #[cfg(windows)]
            copying: false,
            editor: None,
            fullscreen: None,
            drag: None,
            buffer_preview: None,
            bitrate_preview: None,
            listening: None,
            audio: audio::AudioPanel::default(),
            volume: 1.,
            muted: false,
            export_options: Quality::Source.into(),
            encoders: presets::Encoders::Unknown,
            exporting: None,
            deletion: None,
            update: None,
            close_when_idle: false,
            toast: None,
        }
    }

    fn receive(&mut self, state: Snapshot, cx: &mut Context<Self>) {
        if self.audio.pending == Some(state.settings.mix) {
            self.audio.pending = None;
        }
        self.audio.confirm_app(&state.settings.apps);
        if self.connected && state == self.snapshot {
            return;
        }
        let folder_changed =
            !self.connected || state.settings.folder != self.snapshot.settings.folder;
        let saved = state.saved.is_some() && state.saved != self.snapshot.saved;
        let shot = state.screenshot.is_some() && state.screenshot != self.snapshot.screenshot;
        if self.connected
            && (state.notice != self.snapshot.notice
                || state.notice_is_error != self.snapshot.notice_is_error)
            && let Some(text) = &state.notice
        {
            self.show(
                text.clone(),
                if shot {
                    state.screenshot.clone()
                } else if saved {
                    state.saved.clone()
                } else {
                    None
                },
                state.notice_is_error,
                cx,
            );
        }
        let games_changed = !self.connected || state.settings.games != self.snapshot.settings.games;
        if games_changed {
            let current = reclip_core::game_lookup(&state.settings.games);
            self.missing_games = reclip_core::DEFAULT_GAMES
                .iter()
                .any(|(name, _)| !current(name));
        }
        self.connected = true;
        self.snapshot = state;
        self.confirm_color(self.snapshot.settings.accent);
        if games_changed {
            self.confirm_typed_game(cx);
        }
        if folder_changed {
            self.previews.retain_clips(&[], cx);
            self.waveforms.retain_clips(&[]);
            self.library_error = None;
            self.sidebar = ClipList::default();
            self.library = Library::default();
            self.clips = Collection::default();
            self.filter = Filter::default();
            self.search
                .update(cx, |input, cx| input.set_text(String::new(), cx));
            self.reset_storage(cx);
            self.browse.cursor = None;
            self.browse.return_to = None;
            self.picks.clear();
            self.select(None, cx);
            self.drafts.clear();
        }
        if folder_changed || saved {
            if let Some(path) = &self.snapshot.saved {
                self.previews.after_save(path.clone());
            }
            self.scan(cx);
        }
        cx.notify();
    }

    fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        let mix = match &command {
            Command::SetMix(value) => Some(*value),
            _ => None,
        };
        let level = match &command {
            Command::SetAppLevel(exe, level) => Some((exe.clone(), *level)),
            _ => None,
        };
        if self.commands.try_send(command).is_err() {
            self.show("The recorder is busy. Please try again.", None, true, cx);
        } else if let Some(value) = mix {
            self.audio.pending = Some(value);
            cx.notify();
        } else if let Some((exe, level)) = level {
            self.audio
                .sent_app(&self.snapshot.settings.apps, &exe, level);
            cx.notify();
        }
    }

    fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.deleting() || self.saving_library {
            self.close_when_idle = true;
            cx.notify();
            return false;
        }
        if self.exporting.is_some() {
            self.close_when_idle = true;
            self.show("Finishing the export before closing…", None, false, cx);
            return false;
        }
        true
    }

    fn can_save(&self) -> bool {
        self.connected && self.snapshot.can_save()
    }

    fn show(
        &mut self,
        message: impl Into<String>,
        file: Option<PathBuf>,
        error: bool,
        cx: &mut Context<Self>,
    ) {
        let message = message.into();
        if error {
            reclip_core::log::write(&message);
        }
        let timer = cx
            .background_executor()
            .timer(Duration::from_secs(if error { 10 } else { 6 }));
        let timeout = cx.spawn(async move |view, cx| {
            timer.await;
            let _ = view.update(cx, |app, cx| {
                app.toast = None;
                cx.notify();
            });
        });
        self.toast = Some(Toast {
            message,
            file,
            error,
            _timeout: timeout,
        });
        cx.notify();
    }

    fn change_panel(&mut self, panel: Option<Panel>, window: &mut Window, cx: &mut Context<Self>) {
        if self.deleting()
            || (self.saving_library && matches!(self.panel, Some(Panel::Rename | Panel::Storage)))
        {
            return;
        }
        self.stop_hover(cx);
        self.stop_listening(cx);
        if self.panel == Some(Panel::Rename) {
            self.rename = None;
        }
        self.naming = None;
        self.update = None;
        if self.panel == Some(Panel::Delete) && self.deletion.is_some() {
            self.deletion = None;
        }
        if panel.is_some() {
            self.pause_playback();
            window.focus(&self.panel_focus, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        // A shortcut can open a panel before the mouse is released.
        self.buffer_preview = None;
        self.bitrate_preview = None;
        if self.drag.is_some() {
            self.release(cx);
        }
        let audio = panel == Some(Panel::Audio);
        if audio != (self.panel == Some(Panel::Audio)) {
            self.audio = audio::AudioPanel::default();
            if window.is_visible() {
                self.send(Command::WatchAudio(audio), cx);
            }
        }
        let picker = panel == Some(Panel::Windows);
        if picker != (self.panel == Some(Panel::Windows)) && window.is_visible() {
            self.send(Command::WatchWindows(picker), cx);
        }
        if panel != self.panel {
            self.clear_list_filter(cx);
        }
        self.panel = panel;
        self.storage.clear_review();
        if panel == Some(Panel::Storage) {
            self.reset_storage(cx);
        }
        if panel == Some(Panel::Appearance) {
            self.reset_color(cx);
        }
        if panel == Some(Panel::Filters) {
            self.locate_filters();
        }
        self.request_previews(cx);
        if panel == Some(Panel::Export) {
            self.check_encoders(cx);
        }
        cx.notify();
    }

    #[cfg(windows)]
    fn recording_check(&mut self, cx: &mut Context<Self>) {
        use reclip_core::State;
        use std::process::Stdio;
        if self.checking || !matches!(self.snapshot.state, State::Idle | State::Paused) {
            return;
        }
        self.checking = true;
        self.pause_playback();
        cx.notify();
        // Use an independent process so closing the gallery won't interrupt
        // the file write. It must not inherit the gallery's control pipes.
        let with_mic = self.snapshot.settings.mic_enabled();
        let task = cx.background_executor().spawn(async move {
            recorder_command()?
                .arg("--check")
                .args(with_mic.then_some("--with-mic"))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|err| err.to_string())
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |app, cx| {
                app.checking = false;
                match result {
                    Ok(status) if status.success() => app.scan(cx),
                    Ok(_) => {} // The check reports capture failures in its own dialog.
                    Err(err) => app.show(
                        format!("Can't start the recording check. {err}"),
                        None,
                        true,
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_clips(&mut self, cx: &mut Context<Self>) {
        self.previews
            .retry_failed(|image| cx.drop_image(image, None));
        self.waveforms.retry_failed();
        self.scan(cx);
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        if self.deleting() || self.scanning || self.saving_library {
            self.refresh_queued = true;
            return;
        }
        self.refresh_queued = false;
        self.scanning = true;
        let folder = self.snapshot.settings.folder.clone();
        let cache = self.previews.disk.clone();
        let task = cx.background_executor().spawn(async move {
            Collection::load(&folder)
                .map(|clips| {
                    let maintenance = cache.maintenance(&folder, &clips.files);
                    (clips, maintenance)
                })
                .map_err(|error| {
                    // Even an unplugged drive can have an active limit saved
                    // locally. The user must still be able to turn it off.
                    let metadata =
                        library::catalog::Store::for_folder(&folder).and_then(|s| s.load());
                    (error, metadata)
                })
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |app, cx| {
                app.scanning = false;
                if app.deleting() || app.saving_library {
                    app.refresh_queued = true;
                    return;
                }
                if std::mem::take(&mut app.refresh_queued) {
                    app.scan(cx);
                    return;
                }
                match result {
                    Ok((clips, maintenance)) => {
                        app.apply_scan(clips, cx);
                        // Reading and trimming a large cache must never hold
                        // up the appearance of the first gallery page.
                        cx.background_executor()
                            .spawn(async move { maintenance.run() })
                            .detach();
                    }
                    Err((err, metadata)) => {
                        app.stop_hover(cx);
                        match metadata {
                            Ok(catalog) => app.clips.set_catalog(catalog),
                            Err(e) => {
                                app.clips.warning =
                                    Some(format!("Can't read the library settings. {e}"))
                            }
                        }
                        app.reset_storage(cx);
                        app.library_error = Some(folder_error(err));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_scan(&mut self, mut clips: Collection, cx: &mut Context<Self>) {
        self.library_error = None;
        self.stop_hover(cx);
        self.keep_icons(std::mem::take(&mut clips.icons), cx);
        clips.filter(&self.filter, self.browse.oldest_first);
        // New saves may move every tile by one. Keep an open editor or
        // keyboard cursor attached to the same file, even if filtered out.
        let locate = |clip: &Clip| clips.iter().position(|c| c == clip);
        let index = self.editor.as_ref().and_then(|e| locate(&e.clip));
        self.browse.cursor = self
            .browse
            .cursor
            .and_then(|i| self.clips.get(i))
            .and_then(locate);
        self.drafts.retain(|(clip, _)| clips.contains(clip));
        let hidden = index.is_none()
            && self
                .editor
                .as_ref()
                .is_some_and(|e| clips.contains(&e.clip));
        let changed =
            self.clips.catalog.configured_limit_gb() != clips.catalog.configured_limit_gb();
        self.previews.retain_clips(&clips.files, cx);
        self.waveforms.retain_clips(&clips.files);
        self.clips = clips;
        self.picks.retain(self.clips.iter());
        if changed {
            self.reset_storage(cx);
        } else {
            self.plan_storage(cx);
        }
        if hidden {
            // The same retry that select makes for a clip in the list.
            if let Some(editor) = self.editor.as_mut().filter(|e| e.error.is_some()) {
                editor.reopen(self.volume, self.muted, cx);
            }
            self.request_previews(cx);
        } else {
            self.select(index, cx);
        }
    }

    fn select(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.stop_hover(cx);
        let next = index.and_then(|i| self.clips.get(i));
        if next != self.editor.as_ref().map(|e| &e.clip)
            || self.editor.as_ref().is_some_and(|e| e.error.is_some())
        {
            if self.drag.is_some() {
                self.release(cx);
            }
            let next = index.and_then(|i| self.clips.get(i));
            if matches!(self.panel, Some(Panel::Export | Panel::Balance)) {
                self.panel = None;
            }
            if let Some(editor) = self.editor.take() {
                // Keep edits only. The decoder, frame and playback device
                // should be released as soon as the viewer closes.
                if let Some(draft) = editor.draft()
                    && self.clips.contains(&editor.clip)
                {
                    self.drafts.push((editor.clip.clone(), draft));
                    if self.drafts.len() > 32 {
                        self.drafts.remove(0);
                    }
                }
                if let Some(image) = editor.frame {
                    cx.drop_image(image, None);
                }
            }
            self.export_options.mix = None;
            self.editor = next.map(|clip| {
                let draft = self
                    .drafts
                    .iter()
                    .position(|(c, _)| c == clip)
                    .map(|at| self.drafts.remove(at).1);
                Editor::open(clip.clone(), self.volume, self.muted, draft, cx)
            });
        }
        self.request_previews(cx);
        cx.notify();
    }

    // A hotkey save can reorder the gallery between paint and click.
    fn open_clip(&mut self, target: &Clip, cx: &mut Context<Self>) {
        let index = self.clips.iter().position(|clip| clip == target);
        if let Some(index) = index {
            self.sidebar
                .scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
            self.browse.cursor = None;
            self.picks.clear();
            self.select(Some(index), cx);
            if let Some(editor) = &mut self.editor {
                editor.play_on_open();
            }
        }
    }

    fn show_library(&mut self, cx: &mut Context<Self>) {
        if self.panel.is_some() {
            return;
        }
        if let Some(editor) = &self.editor {
            self.browse.return_to = Some(editor.clip.clone());
            self.select(None, cx);
        }
        self.scan(cx);
    }

    // Settings and fullscreen replace the gallery and timeline completely.
    // Retain their completed previews, but don't keep seeking off-screen.
    fn sync_preview_visibility(&mut self, window_visible: bool, cx: &mut Context<Self>) {
        let visible = window_visible
            && self.connected
            && self.fullscreen.is_none()
            && !self.panel.is_some_and(Panel::is_settings);
        if self.waveforms.hidden == visible {
            self.waveforms.hidden = !visible;
            self.previews
                .set_visible(visible, |image| cx.drop_image(image, None));
            self.request_previews(cx);
        }
    }

    fn request_previews(&mut self, cx: &mut Context<Self>) {
        let mut requests = Vec::new();
        if let Some(editor) = &self.editor {
            // A card already knows the duration. Load the cached strip while
            // the player is opening, without making it wait for the decoder.
            let view = if editor.trim.duration > 0 {
                Some(editor.pictured)
            } else {
                self.previews
                    .card(&editor.clip)
                    .map(|(_, ms)| timeline::View::whole(ms))
            };
            if let Some(view) = view {
                requests.push(Request::Strip(editor.clip.clone(), view));
            }
        }
        let visible = if self.editor.is_none() {
            self.library.rows.clone()
        } else if self.sidebar_visible {
            self.sidebar.rows.clone()
        } else {
            0..0
        };
        requests.extend(visible.filter_map(|i| self.clips.get(i).cloned().map(Request::Card)));
        let renaming = self.renaming_target();
        let closing = |clip: &Clip| self.being_deleted(clip) || renaming == Some(clip);
        requests.retain(|r| !closing(r.clip()));
        let warm = self.editor.is_none()
            && !self.deleting()
            && renaming.is_none()
            && self.exporting.is_none();
        let audible = self.editor.as_ref().filter(|e| !closing(&e.clip));
        self.waveforms.request(audible, cx);
        self.previews.request(requests, warm, cx);
    }

    /// It may not exist before the first screenshot.
    fn open_screenshots(&mut self, cx: &mut Context<Self>) {
        let folder = self.snapshot.settings.screenshot_folder.clone();
        if folder.is_dir() {
            self.browse_folder(None, folder, cx);
        } else {
            let text = "No screenshots yet. Reclip creates this folder with the first one.";
            self.show(text, None, false, cx);
        }
    }

    fn open_folder(&mut self, file: Option<PathBuf>, cx: &mut Context<Self>) {
        self.browse_folder(file, self.snapshot.settings.folder.clone(), cx);
    }

    fn browse_folder(&mut self, file: Option<PathBuf>, folder: PathBuf, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async move {
            match file {
                Some(path) => library::reveal(&path),
                None => library::open_folder(&folder),
            }
        });
        cx.spawn(async move |view, cx| {
            if let Err(err) = task.await {
                let _ = view.update(cx, |app, cx| {
                    app.show(format!("Can't open the folder. {err}"), None, true, cx)
                });
            }
        })
        .detach();
    }
}

fn report(message: &str) {
    eprintln!("{message}");
    reclip_core::log::write(message);
    #[cfg(windows)]
    {
        use windows::{
            Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
            core::{HSTRING, w},
        };
        // SAFETY: MessageBoxW uses these NUL-terminated strings synchronously.
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(message),
                w!("Reclip"),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}

#[cfg(windows)]
fn recorder_command() -> Result<std::process::Command, String> {
    let path = std::env::current_exe().map_err(|err| err.to_string())?;
    if path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("reclip.exe"))
    {
        return Err(
            "Keep both programs in their original folder with their original names.".into(),
        );
    }
    Ok(std::process::Command::new(
        path.with_file_name("reclip.exe"),
    ))
}

#[cfg(windows)]
fn open_recorder() -> Result<(), String> {
    recorder_command()?.spawn().map(|_| ()).map_err(|err| {
        format!("Cannot start Reclip. Keep reclip.exe and reclip-gallery.exe together.\n\n{err}")
    })
}

fn main() {
    if let Err(message) = start() {
        report(&message);
    }
}

fn start() -> Result<(), String> {
    if std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--version" || arg == "-V")
    {
        println!("Reclip Gallery {}", reclip_core::VERSION);
        return Ok(());
    }
    // A double-click on either executable opens the same recorder. The parent
    // supplies --linked only when it has established the private control pipes.
    #[cfg(windows)]
    if !std::env::args_os().skip(1).any(|arg| arg == "--linked") {
        return open_recorder();
    }
    reclip_core::log::start("gallery");
    reclip_core::log::write(format_args!("Gallery {} opened", reclip_core::VERSION));
    let (updates, commands) =
        workers::connect().map_err(|err| format!("Cannot connect to the recorder. {err}"))?;
    let previews =
        Previews::start().map_err(|err| format!("Cannot start the thumbnail worker. {err}"))?;
    #[cfg(windows)]
    let platform: Rc<dyn gpui::Platform> = Rc::new(
        gpui_platform_windows::WindowsPlatform::new(false)
            .map_err(|err| format!("Cannot initialize the gallery on this PC.\n\n{err:#}"))?,
    );
    #[cfg(not(windows))]
    let platform = gpui_platform::current_platform(false);
    let application = gpui::Application::with_platform(platform.clone());

    application.run(move |cx: &mut App| {
        // Without them, Windows picks its own interface font.
        if let Err(error) = cx.text_system().add_fonts(theme::fonts()) {
            reclip_core::log::write(format_args!("Can't load the interface font. {error:#}"));
        }
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let min_size = size(px(740.), px(510.));
        let mut dimensions = size(px(1160.), px(762.));
        if let Some(display) = cx.primary_display() {
            let available = display.visible_bounds().size;
            dimensions.width = dimensions
                .width
                .min(available.width - px(36.))
                .max(min_size.width);
            dimensions.height = dimensions
                .height
                .min(available.height - px(80.))
                .max(min_size.height);
        }
        let bounds = Bounds::centered(None, dimensions, cx);
        let task = cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("Reclip".into()),
                    appears_transparent: titlebar::CUSTOM,
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(min_size),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| Gallery::new(updates, commands, previews, platform, window, cx))
            },
        );
        cx.spawn(async move |cx| {
            if let Err(err) = task.await {
                report(&format!(
                    "Cannot open the Reclip gallery. Check your graphics driver.\n\n{err:#}"
                ));
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
    Ok(())
}
