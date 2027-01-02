#![cfg_attr(windows, windows_subsystem = "windows")]

mod apps;
mod audio_panel;
#[cfg(windows)]
mod check;
#[cfg(any(windows, test))]
mod check_stats;
mod config;
mod controller;
mod gallery;
mod leftovers;
mod mic_filter;
mod mux;
mod platform;
mod recording;
mod replay;
mod screenshot;
mod selection;
mod session;
mod storage;
mod talk;
mod updates;

use anyhow::Result;
use reclip_core::{Command, State};
use std::{path::PathBuf, sync::mpsc};

struct SavedClip {
    path: PathBuf,
    source: (u64, u32),
    duration_ms: u64,
}

struct SavedScreenshot {
    path: PathBuf,
    source: (u64, u32),
    size: (u32, u32),
}

/// A short confirmation over the game.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
enum Notice {
    Clip {
        duration_ms: u64,
    },
    /// Names the key that stops it.
    RecordingStarted(Option<String>),
    RecordingSaved {
        duration_ms: u64,
    },
    /// The position in the recording, in seconds.
    Bookmark(u32),
    /// Its width and height.
    Screenshot(u32, u32),
}

#[cfg_attr(not(windows), allow(dead_code))]
enum Input {
    Open,
    Closed(u32),
    TogglePause,
    Folder,
    Quit,
    Command(Command),
    GalleryCommand(u32, Command),
    Started(u64, State),
    BorderAccess(reclip_video::BorderAccess),
    UpdateChecked(u64, updates::Outcome),
    Update(u64, updates::install::Event),
    BorderChanged(u64, bool, bool),
    Audio(u64, Option<String>),
    Microphone(
        u64,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        reclip_core::MicStatus,
    ),
    Ended(u64, Result<()>),
    /// The picture that was asked for, by session.
    Picture(u64, Result<reclip_video::Image, String>),
    Screenshot(Result<SavedScreenshot>),
    /// Names the earlier footage this save used, if capture had ended.
    Saved(Option<u64>, Result<SavedClip>),
    Indexed(PathBuf, std::io::Result<bool>),
    /// A full recording ended, on request or by itself.
    Recorded(u64, recording::Outcome),
    /// Recordings that an earlier crash had interrupted.
    Recovered(Vec<PathBuf>),
    Cleaned(std::io::Result<usize>),
    Inputs(Result<Vec<reclip_core::MicrophoneDevice>>),
    /// Running apps for the picker.
    SoundApps(Result<Vec<String>>),
    /// The state of one app's capture, by session and process.
    AppAudio(u64, u32, Option<String>),
    TestEnded(u64, Result<()>),
}

/// How this run of the recorder began.
#[derive(Default)]
struct Launch {
    /// Start in the tray without opening the gallery.
    background: bool,
    /// The updater installed this version and waits to hear that it works.
    updated: bool,
    /// The updater put this version back after this release didn't work.
    broken: Option<reclip_core::updates::Release>,
}

impl Launch {
    fn read(args: &[std::ffi::OsString]) -> Self {
        let has = |name: &str| args.iter().any(|arg| arg == name);
        Self {
            background: has("--tray"),
            updated: has("--after-update"),
            broken: args
                .iter()
                .skip_while(|arg| *arg != "--update-failed")
                .nth(1)
                .and_then(|tag| reclip_core::updates::Release::parse(tag.to_str()?)),
        }
    }
}

fn run() -> Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        println!("Reclip {}", reclip_core::VERSION);
        return Ok(());
    }
    let exit = args.iter().any(|a| a == "--exit");
    #[cfg(windows)]
    {
        if args.first().is_some_and(|arg| arg == updates::query::FLAG) {
            updates::query::serve(args.get(1).and_then(|s| s.to_str()));
            return Ok(());
        }
        if args
            .first()
            .is_some_and(|arg| arg == updates::download::FLAG)
        {
            updates::download::serve(&args[1..]);
            return Ok(());
        }
        if args.first().is_some_and(|arg| arg == updates::apply::FLAG) {
            updates::apply::serve(&args[1..]);
            return Ok(());
        }
        if args
            .first()
            .is_some_and(|arg| arg == updates::package::CHECK)
        {
            updates::package::check(
                args.get(1)
                    .map_or(std::path::Path::new("."), |s| s.as_ref()),
            );
            return Ok(());
        }
        reclip_core::log::start("recorder");
        let test = args.iter().any(|arg| arg == "--check");
        if test || !exit {
            platform::require_media()?;
        }
        if test {
            return check::run(args.iter().any(|arg| arg == "--with-mic"));
        }
    }
    let launch = Launch::read(&args);
    let (tx, rx) = mpsc::channel();
    let Some(tray) = platform::Tray::start(tx.clone(), exit, launch.background)? else {
        // Someone opened the new version before the updater did.
        #[cfg(windows)]
        if launch.updated {
            updates::apply::announce();
        }
        return Ok(());
    };
    controller::run(tx, rx, tray, launch)
}

fn main() -> std::process::ExitCode {
    if let Err(error) = run() {
        reclip_core::log::write(format_args!("Reclip stopped: {error:#}"));
        // The updater restores the earlier version instead. A message would
        // keep this one running until someone closes it.
        if !std::env::args_os().any(|arg| arg == "--after-update") {
            platform::show_error(&format!("{error:#}"));
        }
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
