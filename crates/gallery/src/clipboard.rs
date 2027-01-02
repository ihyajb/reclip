//! Place the selected files on the Windows clipboard like Explorer's Copy.
//! Never put an unexported selection or an automatic save on the clipboard.
use gpui::Context;
use std::{path::PathBuf, thread};
use windows::{
    Win32::{
        System::Com::CoTaskMemFree,
        System::{
            Com::IDataObject,
            Ole::{OleFlushClipboard, OleInitialize, OleSetClipboard, OleUninitialize},
        },
        UI::Shell::{
            BHID_DataObject, Common::ITEMIDLIST, SHCreateShellItemArrayFromIDLists,
            SHParseDisplayName,
        },
    },
    core::{HSTRING, Result},
};

use crate::Gallery;

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Paired with successful OleInitialize on this same worker.
        unsafe { OleUninitialize() }
    }
}

pub fn sequence() -> u32 {
    // SAFETY: This just reads the window station's clipboard change counter.
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

struct ItemId(*mut ITEMIDLIST);

impl Drop for ItemId {
    fn drop(&mut self) {
        // SAFETY: The shell allocated it for us, and nothing else keeps it.
        unsafe { CoTaskMemFree(Some(self.0.cast())) }
    }
}

/// The same object Explorer offers for these files. Needs an apartment.
fn data_object(paths: &[PathBuf]) -> Result<IDataObject> {
    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        let mut id = std::ptr::null_mut();
        // SAFETY: The path and the output pointer live through the call.
        unsafe { SHParseDisplayName(&HSTRING::from(path.as_path()), None, &mut id, 0, None)? };
        items.push(ItemId(id));
    }
    let ids: Vec<_> = items.iter().map(|item| item.0.cast_const()).collect();
    // SAFETY: The array copies the identifiers, which live through the call.
    unsafe { SHCreateShellItemArrayFromIDLists(&ids)?.BindToHandler(None, &BHID_DataObject) }
}

fn copy(paths: &[PathBuf], expected: u32) -> Result<bool> {
    // SAFETY: This is a dedicated STA. The shell object and the source paths
    // live through the flush, so paste still works after this thread exits.
    unsafe {
        OleInitialize(None)?;
        let _apartment = Apartment;
        let data = data_object(paths)?;
        // The shell or a long render can outlive the next Copy. Check before
        // the write. Windows does not offer an atomic compare-and-set here.
        if sequence() != expected {
            return Ok(false);
        }
        OleSetClipboard(&data)?;
        OleFlushClipboard()?;
        Ok(true)
    }
}

pub async fn copy_paths(paths: Vec<PathBuf>, expected: u32) -> std::result::Result<(), String> {
    let (tx, rx) = async_channel::bounded(1);
    thread::Builder::new()
        .name("copy-clip".into())
        .spawn(move || {
            let result = if paths.iter().all(|path| path.is_file()) {
                match copy(&paths, expected) {
                    Ok(true) => Ok(()),
                    Ok(false) => Err("Clipboard changed. Use Copy file to replace it.".into()),
                    Err(err) if paths.len() == 1 => Err(format!("Can't copy this file. {err}")),
                    Err(err) => Err(format!("Can't copy these files. {err}")),
                }
            } else if paths.len() > 1 {
                Err(
                    "Some of these files are unavailable. Refresh the gallery and try again."
                        .into(),
                )
            } else {
                Err("This file is unavailable. Refresh the gallery and try again.".to_owned())
            };
            let _ = tx.try_send(result);
        })
        .map_err(|err| format!("Can't start the clipboard worker. {err}"))?;
    rx.recv()
        .await
        .map_err(|_| "The clipboard worker stopped.")?
}

impl Gallery {
    pub(super) fn copy_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.copying {
            return;
        }
        let before = sequence();
        self.copying = true;
        cx.spawn(async move |view, cx| {
            let count = paths.len();
            let video = |path: &PathBuf| path.extension().is_some_and(|e| e == "mp4");
            let what = if paths.iter().all(video) {
                "MP4"
            } else {
                "File"
            };
            let result = copy_paths(paths, before).await;
            let _ = view.update(cx, |app, cx| {
                app.copying = false;
                match result {
                    Ok(()) if count == 1 => {
                        let message = format!("{what} copied. Paste it with Ctrl+V.");
                        app.show(message, None, false, cx)
                    }
                    Ok(()) => {
                        let message = format!("{count} MP4s copied. Paste them with Ctrl+V.");
                        app.show(message, None, false, cx)
                    }
                    Err(reason) => app.show(reason, None, true, cx),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::Win32::{
        System::{
            DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
            Ole::CF_HDROP,
        },
        UI::Shell::{
            DragQueryFileW, HDROP, IShellItemArray, SHCreateShellItemArrayFromDataObject,
            SIGDN_FILESYSPATH,
        },
    };

    // Reads the object back without touching the clipboard.
    #[test]
    fn several_files_travel_together() {
        let folder = tempfile::tempdir().unwrap();
        let names = ["one.mp4", "two 漢字.mp4", "three.mp4"];
        let paths = names.map(|name| folder.path().canonicalize().unwrap().join(name));
        for path in &paths {
            std::fs::write(path, b"clip").unwrap();
        }
        // The shell doesn't take the \\?\ form that canonicalize returns.
        let plain = paths.map(|p| PathBuf::from(p.to_str().unwrap().trim_start_matches(r"\\?\")));
        // SAFETY: This thread owns the apartment and every object in it.
        unsafe {
            OleInitialize(None).unwrap();
            let _apartment = Apartment;
            let data = data_object(&plain).unwrap();
            let items: IShellItemArray = SHCreateShellItemArrayFromDataObject(&data).unwrap();
            assert_eq!(items.GetCount().unwrap(), 3);
            for (i, path) in plain.iter().enumerate() {
                let item = items.GetItemAt(i as u32).unwrap();
                let name = item.GetDisplayName(SIGDN_FILESYSPATH).unwrap();
                assert_eq!(PathBuf::from(name.to_string().unwrap()), *path);
                CoTaskMemFree(Some(name.0.cast()));
            }
            assert!(data_object(&[plain[0].with_file_name("missing.mp4")]).is_err());
        }
    }

    #[test]
    #[ignore = "replaces the interactive Windows clipboard. Use an isolated desktop"]
    fn copied_file_survives_worker_exit() {
        let file = std::env::current_exe().unwrap();
        let target = [file.clone()];
        let before = sequence();
        assert!(
            thread::spawn(move || copy(&target, before))
                .join()
                .unwrap()
                .unwrap()
        );
        // A second, delayed export must leave the newer clipboard intact.
        let changed = sequence();
        assert_ne!(changed, before);
        let target = [file.clone()];
        assert!(
            !thread::spawn(move || copy(&target, before))
                .join()
                .unwrap()
                .unwrap()
        );
        assert_eq!(sequence(), changed);
        // SAFETY: Only read the shell-owned handle while the clipboard is open.
        let name = unsafe {
            OpenClipboard(None).unwrap();
            let drop = HDROP(GetClipboardData(u32::from(CF_HDROP.0)).unwrap().0);
            let mut name = vec![0; DragQueryFileW(drop, 0, None) as usize + 1];
            let len = DragQueryFileW(drop, 0, Some(&mut name));
            CloseClipboard().unwrap();
            OsString::from_wide(&name[..len as usize])
        };
        assert_eq!(
            PathBuf::from(name).canonicalize().unwrap(),
            file.canonicalize().unwrap()
        );
    }
}
