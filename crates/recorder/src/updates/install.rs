//! The recorder's side of an update. A worker runs the download and then a
//! copy of Reclip that does the swap, so the controller never waits for either.
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    ptr::null_mut,
    sync::{Arc, mpsc::Sender},
    thread::{self, JoinHandle},
    time::Duration,
};

use parking_lot::Mutex;
use reclip_core::updates::{Install, Release};
use windows_sys::{
    Win32::{
        Foundation::ERROR_SUCCESS,
        System::{
            Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW},
            Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW},
        },
    },
    core::w,
};

use super::{
    apply,
    download::{self, Message},
    package::Problem,
};
use crate::Input;

/// The copy that swaps the files. It can't run from the folder it replaces.
const UPDATER: &str = "reclip-updater.exe";

pub enum Event {
    Progress(u8),
    /// The release is stored for the next time Reclip opens.
    Stored,
    Prepared(Prepared),
    Failed(Problem),
}

/// The updater is running and waits for this process to close. Dropping this
/// without `go` makes it leave everything as it is.
pub struct Prepared(ChildStdin);

impl Prepared {
    pub fn go(mut self, gallery: bool) -> std::io::Result<()> {
        let line: &[u8] = if gallery { b"gallery\n" } else { b"tray\n" };
        self.0.write_all(line)?;
        self.0.flush()
    }
}

/// The helper process that is running now, if any.
#[derive(Default)]
struct Slot {
    cancelled: bool,
    child: Option<Child>,
}

struct Job {
    release: Release,
    apply: bool,
    slot: Arc<Mutex<Slot>>,
}

pub struct Updater {
    folder: PathBuf,
    /// The folder the setup program installed this copy into.
    target: Option<PathBuf>,
    failure: Option<String>,
    percent: u8,
    restarting: bool,
    generation: u64,
    job: Option<Job>,
    worker: Option<JoinHandle<()>>,
    /// Quitting never waits for this one.
    cleaner: Option<JoinHandle<()>>,
}

impl Updater {
    pub fn load(settings: &Path) -> Self {
        Self {
            folder: settings.with_file_name("update"),
            target: installed(),
            failure: None,
            percent: 0,
            restarting: false,
            generation: 0,
            job: None,
            worker: None,
            cleaner: None,
        }
    }

    /// Remove a finished or unwanted update. Right after an update, call this
    /// only once the new version works. Until then the updater needs the
    /// earlier programs that it keeps in the same folder.
    pub fn clean(&mut self) {
        if self.job.is_some() || !self.folder.exists() {
            return;
        }
        let folder = self.folder.clone();
        self.cleaner = Some(thread::spawn(move || {
            // The updater that started this copy is about to exit.
            for _ in 0..40 {
                if fs::remove_dir_all(&folder).is_ok() || !folder.exists() {
                    return;
                }
                thread::sleep(Duration::from_millis(250));
            }
        }));
    }

    pub fn supported(&self) -> bool {
        self.target.is_some()
    }

    pub fn state(&self) -> Install {
        if self.target.is_none() {
            Install::Portable
        } else if self.restarting {
            Install::Restarting
        } else if self.job.as_ref().is_some_and(|job| job.apply) {
            Install::Downloading(self.percent)
        } else if let Some(text) = &self.failure {
            Install::Failed(text.clone())
        } else {
            Install::Ready
        }
    }

    pub fn fail(&mut self, message: String) {
        self.failure = Some(message);
    }

    /// Download a release. With `apply`, also start the updater.
    pub fn start(&mut self, release: Release, apply: bool, tx: Sender<Input>) {
        let Some(target) = self.target.clone() else {
            return;
        };
        if let Some(job) = &self.job
            && job.release == release
            && (job.apply || !apply)
        {
            return;
        }
        self.cancel();
        self.failure = None;
        self.percent = 0;
        self.generation += 1;
        let id = self.generation;
        let slot = Arc::new(Mutex::new(Slot::default()));
        let previous = [self.worker.take(), self.cleaner.take()];
        self.job = Some(Job {
            release: release.clone(),
            apply,
            slot: slot.clone(),
        });
        let (folder, sender) = (self.folder.clone(), tx.clone());
        let worker = thread::Builder::new().name("update".into()).spawn(move || {
            // Only one of these may use the folder at a time.
            for thread in previous.into_iter().flatten() {
                let _ = thread.join();
            }
            let report = |event| {
                let _ = sender.send(Input::Update(id, event));
            };
            let result = download(&release, &folder, &slot, &report).and_then(|()| {
                if apply {
                    prepare(&release, &folder, &target, &slot).map(Event::Prepared)
                } else {
                    Ok(Event::Stored)
                }
            });
            report(result.unwrap_or_else(Event::Failed));
        });
        match worker {
            Ok(worker) => self.worker = Some(worker),
            Err(error) => {
                let _ = tx.send(Input::Update(id, Event::Failed(error.into())));
            }
        }
    }

    /// Only the startup hold can automatically install an update. After it
    /// ends, a download that also installs came from an explicit click.
    pub fn cancel_automatic(&mut self, startup: bool) {
        if self.job.as_ref().is_some_and(|job| startup || !job.apply) {
            self.cancel();
        }
    }

    /// Stop the helper. A late result has an old number and is ignored.
    pub fn cancel(&mut self) {
        self.generation += 1;
        self.failure = None;
        if let Some(job) = self.job.take() {
            let mut slot = job.slot.lock();
            slot.cancelled = true;
            if let Some(child) = &mut slot.child {
                let _ = child.kill();
            }
        }
    }

    /// Returns the waiting updater once Reclip should close. `quiet` hides
    /// ordinary network trouble that the user didn't ask about.
    pub fn handle(&mut self, id: u64, event: Event, quiet: bool) -> Option<Prepared> {
        if id != self.generation {
            return None;
        }
        match event {
            Event::Progress(percent) => {
                self.percent = percent;
                return None;
            }
            Event::Stored => {}
            Event::Prepared(prepared) => {
                self.job = None;
                self.restarting = true;
                return Some(prepared);
            }
            Event::Failed(problem) => {
                reclip_core::log::write(format_args!("Update stopped. {problem}"));
                let asked = self.job.as_ref().is_some_and(|job| job.apply) && !quiet;
                if asked || problem == Problem::Untrusted {
                    self.failure = Some(problem.to_string());
                }
            }
        }
        self.job = None;
        None
    }

    /// The updater went away before Reclip could close.
    pub fn abandoned(&mut self, error: std::io::Error) {
        self.restarting = false;
        self.failure = Some(Problem::from(error).to_string());
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
}

impl Drop for Updater {
    fn drop(&mut self) {
        self.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Start a helper unless the job was cancelled in the meantime.
fn launch(
    command: &mut Command,
    slot: &Mutex<Slot>,
) -> Result<(Option<ChildStdin>, ChildStdout), Problem> {
    let mut slot = slot.lock();
    if slot.cancelled {
        return Err(Problem::Offline);
    }
    let mut child = command
        .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let input = child.stdin.take();
    let output = child.stdout.take().expect("piped output");
    slot.child = Some(child);
    Ok((input, output))
}

fn download(
    release: &Release,
    folder: &Path,
    slot: &Mutex<Slot>,
    report: &impl Fn(Event),
) -> Result<(), Problem> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg(download::FLAG)
        .arg(release.tag())
        .arg(folder)
        .stdin(Stdio::null());
    let (_, output) = launch(&mut command, slot)?;
    let mut result = Err(Problem::Offline);
    // About a hundred short lines. Never read without a limit.
    for line in BufReader::new(output.take(64 * 1024)).lines() {
        match serde_json::from_str(&line?) {
            Ok(Message::Percent(percent)) => report(Event::Progress(percent.min(100))),
            Ok(Message::Done(done)) => result = done,
            Err(_) => break,
        }
    }
    if let Some(mut child) = slot.lock().child.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn prepare(
    release: &Release,
    folder: &Path,
    target: &Path,
    slot: &Mutex<Slot>,
) -> Result<Prepared, Problem> {
    let updater = folder.join(UPDATER);
    fs::copy(std::env::current_exe()?, &updater)?;
    let mut command = Command::new(updater);
    command
        .arg(apply::FLAG)
        .arg(release.tag())
        .arg(target)
        // Its working folder must not keep the program folder in use.
        .current_dir(folder)
        .stdin(Stdio::piped());
    let (input, output) = launch(&mut command, slot)?;
    let mut line = String::new();
    BufReader::new(output.take(64)).read_line(&mut line)?;
    let mut slot = slot.lock();
    if line.trim_end() != apply::READY || slot.cancelled {
        if let Some(child) = &mut slot.child {
            let _ = child.kill();
        }
        return Err(Problem::Untrusted);
    }
    // Quitting must not stop the updater any more.
    slot.child = None;
    input.map(Prepared).ok_or(Problem::Offline)
}

/// The setup program records where it put Reclip. Anything else is a portable
/// copy, even if an installed one exists too.
fn installed() -> Option<PathBuf> {
    let mut value = [0u16; 1024];
    let mut bytes = size_of_val(&value) as u32;
    // SAFETY: The strings are static and terminated. The buffer is writable
    // for the byte count passed in, and Windows terminates the result.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            // AppId in packaging\setup.iss.
            w!(
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{0EA7B4DD-1054-4876-8240-5C0DD2946726}_is1"
            ),
            w!("InstallLocation"),
            RRF_RT_REG_SZ,
            null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = value.iter().position(|&c| c == 0)?;
    let recorded = PathBuf::from(String::from_utf16(&value[..end]).ok()?);
    let exe = std::env::current_exe().ok()?;
    let folder = exe.parent()?;
    let same = fs::canonicalize(&recorded).ok()? == fs::canonicalize(folder).ok()?;
    same.then(|| folder.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn updater(folder: &Path) -> Updater {
        let mut updater = Updater::load(&folder.join("settings.json"));
        updater.target = Some(folder.to_owned());
        updater
    }

    fn job(updater: &mut Updater, apply: bool) -> u64 {
        updater.generation += 1;
        updater.job = Some(Job {
            release: Release::parse("v9.0.0").unwrap(),
            apply,
            slot: Default::default(),
        });
        updater.generation
    }

    #[test]
    fn a_portable_copy_never_downloads_anything() {
        let temp = tempfile::tempdir().unwrap();
        let mut updater = Updater::load(&temp.path().join("settings.json"));
        // Tests run from Cargo's folder, which no setup program made.
        assert!(!updater.supported());
        let (tx, rx) = std::sync::mpsc::channel();
        updater.start(Release::parse("v9.0.0").unwrap(), true, tx);
        assert!(!updater.busy() && rx.recv().is_err());
        assert_eq!(updater.state(), Install::Portable);
    }

    #[test]
    fn late_events_from_a_cancelled_update_change_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let mut updater = updater(temp.path());
        let id = job(&mut updater, true);
        updater.handle(id, Event::Progress(40), false);
        assert_eq!(updater.state(), Install::Downloading(40));
        updater.cancel();
        assert_eq!(updater.state(), Install::Ready);
        updater.handle(id, Event::Progress(50), false);
        updater.handle(id, Event::Failed(Problem::Untrusted), false);
        assert_eq!(updater.state(), Install::Ready);
    }

    #[test]
    fn opting_out_stops_automatic_work_but_keeps_an_explicit_update() {
        let temp = tempfile::tempdir().unwrap();
        let mut updater = updater(temp.path());
        for (startup, apply) in [(true, true), (false, false)] {
            let id = job(&mut updater, apply);
            updater.cancel_automatic(startup);
            assert!(!updater.busy());
            updater.handle(id, Event::Failed(Problem::Untrusted), false);
            assert_eq!(updater.state(), Install::Ready);
        }
        let id = job(&mut updater, true);
        updater.cancel_automatic(false);
        updater.handle(id, Event::Progress(50), false);
        assert_eq!(updater.state(), Install::Downloading(50));
    }

    #[test]
    fn only_requested_or_suspicious_failures_are_shown() {
        let temp = tempfile::tempdir().unwrap();
        let mut updater = updater(temp.path());
        for (apply, quiet, problem, shown) in [
            (true, false, Problem::Offline, true),
            (true, true, Problem::Offline, false),
            (false, false, Problem::Missing, false),
            (false, true, Problem::Untrusted, true),
        ] {
            updater.failure = None;
            let id = job(&mut updater, apply);
            updater.handle(id, Event::Failed(problem), quiet);
            assert!(!updater.busy());
            assert_eq!(matches!(updater.state(), Install::Failed(_)), shown);
        }
    }

    #[test]
    fn earlier_programs_stay_until_the_new_version_works() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("update");
        fs::create_dir_all(folder.join("previous")).unwrap();
        fs::write(folder.join("previous").join("reclip.exe"), b"old").unwrap();
        let settings = temp.path().join("settings.json");
        fs::write(&settings, b"{}").unwrap();
        let mut updater = Updater::load(&settings);
        assert!(folder.exists());
        updater.clean();
        updater.cleaner.take().unwrap().join().unwrap();
        assert!(!folder.exists() && settings.exists());
    }
}
