//! The editor is a disposable child. Pipes are private to this process pair.
//! One replaceable state snapshot prevents a busy editor blocking recording.
use crate::{Input, platform};
use anyhow::{Context, Result};
use parking_lot::Mutex;
use reclip_core::{AudioLevels, Snapshot};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        mpsc::{Sender, SyncSender, sync_channel},
    },
    thread,
};

#[derive(Default)]
struct Pending {
    state: Option<Arc<Snapshot>>,
    levels: Option<AudioLevels>,
}

impl Pending {
    fn encode(self, line: &mut Vec<u8>) -> serde_json::Result<()> {
        line.clear();
        if let Some(state) = self.state {
            serde_json::to_writer(&mut *line, state.as_ref())?;
            line.push(b'\n');
        }
        if let Some(levels) = self.levels {
            line.push(b'@');
            serde_json::to_writer(&mut *line, &levels)?;
            line.push(b'\n');
        }
        Ok(())
    }
}

pub struct Gallery {
    child: Child,
    latest: Arc<Mutex<Pending>>,
    wake: SyncSender<()>,
}

impl Gallery {
    pub fn open(tx: Sender<Input>) -> Result<Self> {
        let name = if cfg!(windows) {
            "reclip-gallery.exe"
        } else {
            "reclip-gallery"
        };
        let exe = std::env::current_exe()?.with_file_name(name);
        let mut child = Command::new(&exe)
            .arg("--linked")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| {
                format!(
                    "Cannot open {}. Keep both Reclip programs in one folder.",
                    exe.display()
                )
            })?;
        let pid = child.id();
        let input = child
            .stdout
            .take()
            .context("Gallery command pipe was unavailable")?;
        let mut output = child
            .stdin
            .take()
            .context("Gallery state pipe was unavailable")?;
        thread::Builder::new()
            .name("gallery-commands".into())
            .spawn(move || {
                for line in BufReader::new(input).lines().map_while(Result::ok) {
                    if let Ok(command) = serde_json::from_str(&line)
                        && tx.send(Input::GalleryCommand(pid, command)).is_err()
                    {
                        return;
                    }
                }
                let _ = tx.send(Input::Closed(pid));
            })?;

        let latest = Arc::new(Mutex::new(Pending::default()));
        let shared = latest.clone();
        let (wake, receiver) = sync_channel(1);
        thread::Builder::new()
            .name("gallery-state".into())
            .spawn(move || {
                let mut line = Vec::new();
                while receiver.recv().is_ok() {
                    let update = std::mem::take(&mut *shared.lock());
                    if update.encode(&mut line).is_ok()
                        && !line.is_empty()
                        && output
                            .write_all(&line)
                            .and_then(|_| output.flush())
                            .is_err()
                    {
                        break;
                    }
                    // Reuse the buffer for snapshots and 10 Hz meters. Don't
                    // retain a large list of window titles after the picker.
                    if line.capacity() > 16 * 1024 {
                        line = Vec::new();
                    }
                }
            })?;
        Ok(Self {
            child,
            latest,
            wake,
        })
    }

    pub fn send(&self, state: Arc<Snapshot>) {
        self.latest.lock().state = Some(state);
        let _ = self.wake.try_send(());
    }
    pub fn meters(&self, levels: AudioLevels) {
        self.latest.lock().levels = Some(levels);
        let _ = self.wake.try_send(());
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn activate(&mut self) -> bool {
        if matches!(self.child.try_wait(), Ok(None)) {
            platform::focus_gallery(self.pid());
            true
        } else {
            false
        }
    }

    pub fn close(self) {
        let Self {
            mut child, wake, ..
        } = self;
        // Signal EOF. The editor can shut its media workers down on the UI thread.
        drop(wake);
        thread::spawn(move || {
            if let Ok(status) = child.wait()
                && !status.success()
            {
                platform::show_error(&format!(
                    "The Reclip gallery exited unexpectedly ({status}). The recorder is still in the tray."
                ));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reusing_the_pipe_buffer_preserves_message_boundaries() {
        let state = Arc::new(Snapshot::default());
        let levels = AudioLevels::default();
        let mut buffer = Vec::new();
        let mut expected = serde_json::to_vec(state.as_ref()).unwrap();
        expected.push(b'\n');
        let line = format!("@{}\n", serde_json::to_string(&levels).unwrap());
        expected.extend_from_slice(line.as_bytes());
        Pending {
            state: Some(state),
            levels: Some(levels),
        }
        .encode(&mut buffer)
        .unwrap();
        assert_eq!(buffer, expected);
        Pending {
            state: None,
            levels: Some(levels),
        }
        .encode(&mut buffer)
        .unwrap();
        assert_eq!(buffer, line.as_bytes());
        Pending::default().encode(&mut buffer).unwrap();
        assert!(buffer.is_empty());
    }
}
