//! Stars and renames follow file identities, even if a save or sort changes
//! which card is under the pointer. All disk work stays off the render thread.
use crate::{
    Gallery, Panel,
    collection::{caption, game_name},
    delete::wait_for_release,
    text_input::{InputEvent, TextInput},
    theme::*,
};
use gpui::{Context, Div, Entity, Role, Task, Toggled, Window, div, prelude::*, px, rgb, rgba};
use reclip_core::{
    Command,
    library::{
        Clip, RenameTarget,
        catalog::{Catalog, Store},
        rename_path,
    },
};
use std::{collections::HashSet, io};

// Keep at most one pending choice per file. Fast consecutive stars can
// arrive before the first write completes, especially on a busy drive.
#[derive(Default)]
pub(super) struct Favorites {
    writing: Vec<(Clip, bool)>,
    pending: Vec<(Clip, bool)>,
}

impl Favorites {
    fn choice(&self, clip: &Clip) -> Option<bool> {
        self.pending
            .iter()
            .chain(&self.writing)
            .find_map(|(target, value)| (target == clip).then_some(*value))
    }

    fn set(&mut self, clip: Clip, value: bool) {
        if let Some((_, choice)) = self.pending.iter_mut().find(|(file, _)| file == &clip) {
            *choice = value;
        } else {
            self.pending.push((clip, value));
        }
    }

    fn set_all(&mut self, clips: Vec<Clip>, value: bool) {
        let paths: HashSet<_> = clips.iter().map(|clip| &clip.path).collect();
        self.pending.retain(|(clip, _)| !paths.contains(&clip.path));
        self.pending.extend(clips.into_iter().map(|c| (c, value)));
    }
}

pub(super) struct Rename {
    clip: Clip,
    ready: Option<io::Result<RenameTarget>>,
    error: Option<String>,
    _preflight: Task<()>,
}

impl Gallery {
    pub(super) fn selected_clip(&self) -> Option<Clip> {
        if self.editor.is_none() && !self.picks.is_empty() {
            return self.picked().pop().filter(|_| self.picks.len() == 1);
        }
        self.editor
            .as_ref()
            .map(|e| &e.clip)
            .or_else(|| {
                self.browse
                    .cursor
                    .filter(|i| self.library.rows.contains(i))
                    .and_then(|i| self.clips.get(i))
            })
            .cloned()
    }

    pub(super) fn favorite_button(
        &self,
        clip: &Clip,
        library: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let selected = self.starred(clip);
        let label = if selected {
            "Remove from favorites (Ctrl+D)"
        } else {
            "Add to favorites (Ctrl+D)"
        };
        let target = clip.clone();
        control(
            clip_id(
                if library { "star-item" } else { "star-current" },
                &clip.path,
            ),
            label,
        )
        .size(px(30.))
        .role(Role::CheckBox)
        .aria_toggled(if selected {
            Toggled::True
        } else {
            Toggled::False
        })
        .tooltip(hint(label))
        .hover(|s| s.bg(rgb(TINT)))
        .child(
            icon(
                if selected {
                    Icon::StarFilled
                } else {
                    Icon::Star
                },
                17.,
            )
            .text_color(rgb(if selected { ALERT } else { 0xd0d0d0 })),
        )
        .on_click(cx.listener(move |app, _, _, cx| app.toggle_favorite(target.clone(), cx)))
    }

    pub(super) fn toggle_favorite(&mut self, clip: Clip, cx: &mut Context<Self>) {
        if self.panel.is_some() || !self.clips.contains(&clip) {
            return;
        }
        let chosen = !self.starred(&clip);
        self.favorites.set(clip, chosen);
        if !self.saving_library {
            self.save_stars(cx);
        }
        cx.notify();
    }

    pub(super) fn set_favorites(&mut self, clips: Vec<Clip>, value: bool, cx: &mut Context<Self>) {
        if self.panel.is_some() || clips.is_empty() {
            return;
        }
        self.favorites.set_all(clips, value);
        if !self.saving_library {
            self.save_stars(cx);
        }
        cx.notify();
    }

    pub(super) fn starred(&self, clip: &Clip) -> bool {
        self.favorites
            .choice(clip)
            .unwrap_or_else(|| self.clips.catalog.favorite(clip))
    }

    fn save_stars(&mut self, cx: &mut Context<Self>) {
        self.favorites.writing = std::mem::take(&mut self.favorites.pending);
        let choices = self.favorites.writing.clone();
        self.edit_catalog(move |store| store.set_favorites(&choices), cx);
    }

    // Never let an older directory scan undo an edit. A save during a write
    // will trigger one fresh scan when the operation finishes.
    pub(super) fn begin_library_edit(&mut self) {
        self.saving_library = true;
        self.refresh_queued |= self.scanning;
    }

    pub(super) fn end_library_edit(&mut self, ok: bool, cx: &mut Context<Self>) {
        self.saving_library = false;
        if !ok && self.connected {
            self.close_when_idle = false;
        }
        if !self.favorites.pending.is_empty() {
            self.save_stars(cx);
            return;
        }
        if self.close_when_idle && self.exporting.is_none() {
            if ok || !self.connected {
                cx.quit();
                return;
            }
            self.close_when_idle = false;
        }
        if self.refresh_queued && !self.scanning {
            self.scan(cx);
        }
        cx.notify();
    }

    pub(super) fn edit_catalog(
        &mut self,
        edit: impl FnOnce(Store) -> io::Result<Catalog> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.saving_library || self.deleting() {
            return;
        }
        self.begin_library_edit();
        // A folder picker can acknowledge a change after the user starred
        // two clips. Finish that batch in the folder it came from.
        let folder = self
            .favorites
            .writing
            .first()
            .and_then(|(clip, _)| clip.path.parent())
            .map(std::path::Path::to_owned)
            .unwrap_or_else(|| self.snapshot.settings.folder.clone());
        let path = folder.clone();
        let worker = cx
            .background_executor()
            .spawn(async move { Store::for_folder(&path).and_then(edit) });
        cx.spawn(async move |view, cx| {
            let result = worker.await;
            let _ = view.update(cx, |app, cx| {
                let current = folder == app.snapshot.settings.folder;
                app.apply_catalog(current, result, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_catalog(
        &mut self,
        current: bool,
        result: io::Result<Catalog>,
        cx: &mut Context<Self>,
    ) {
        let written = std::mem::take(&mut self.favorites.writing);
        let mut success = result.is_ok();
        match result {
            Ok(catalog) => {
                if written
                    .iter()
                    .any(|(c, value)| catalog.favorite(c) != *value)
                {
                    self.show(
                        "A clip changed while saving favorites. Check the refreshed list.",
                        None,
                        true,
                        cx,
                    );
                    self.refresh_queued = true;
                    success = false;
                }
                if current {
                    let limit_changed =
                        self.clips.catalog.configured_limit_gb() != catalog.configured_limit_gb();
                    let cleanup = limit_changed || catalog.limit_gb().is_some();
                    self.clips.set_catalog(catalog);
                    if self.filter.favorites {
                        self.refilter(cx);
                    }
                    if limit_changed {
                        self.reset_storage(cx);
                    } else {
                        self.plan_storage(cx);
                    }
                    if cleanup {
                        self.send(Command::StorageChanged, cx);
                    }
                }
            }
            Err(e) => {
                let message = format!("Couldn't save library changes. {e}");
                if !self.connected {
                    crate::report(&message);
                }
                self.show(message, None, true, cx);
                self.refresh_queued = true;
            }
        }
        self.end_library_edit(success, cx);
    }

    pub(super) fn rename_button(
        &self,
        clip: &Clip,
        library: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let target = clip.clone();
        small(
            clip_id(
                if library {
                    "rename-file"
                } else {
                    "rename-current"
                },
                &clip.path,
            ),
            "Rename clip (F2)",
            Icon::Pencil,
        )
        .on_click(cx.listener(move |app, _, w, cx| app.ask_rename(target.clone(), w, cx)))
    }

    pub(super) fn rename_field(window: &mut Window, cx: &mut Context<Self>) -> Entity<TextInput> {
        let input = cx.new(|cx| TextInput::new("Clip name", cx));
        cx.subscribe_in(&input, window, |app, _, event, w, cx| {
            if app.panel != Some(Panel::Rename) || app.saving_library {
                return;
            }
            match event {
                InputEvent::Changed => {
                    if let Some(request) = &mut app.rename {
                        request.error = None;
                    }
                    cx.notify();
                }
                InputEvent::Cancel => app.change_panel(None, w, cx),
                InputEvent::Submit => app.confirm_rename(w, cx),
            }
        })
        .detach();
        input
    }

    fn prepare_rename(&self, clip: Clip, cx: &mut Context<Self>) -> Task<()> {
        let folder = self.snapshot.settings.folder.clone();
        let worker = cx
            .background_executor()
            .spawn(async move { RenameTarget::prepare(clip, folder) });
        cx.spawn(async move |view, cx| {
            let result = worker.await;
            let _ = view.update(cx, |app, cx| {
                if let Some(request) = &mut app.rename {
                    request.ready = Some(result);
                    cx.notify();
                }
            });
        })
    }

    pub(super) fn ask_rename(&mut self, clip: Clip, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel.is_some()
            || self.drag.is_some()
            || self.saving_library
            || !self.clips.contains(&clip)
        {
            return;
        }
        if self.exporting.is_some() {
            self.show(
                "Finish or cancel the export before renaming a clip.",
                None,
                false,
                cx,
            );
            return;
        }
        self.toast = None;
        let label = caption(&self.clips.catalog, &clip).0.into_owned();
        self.rename = Some(Rename {
            _preflight: self.prepare_rename(clip.clone(), cx),
            clip,
            ready: None,
            error: None,
        });
        self.change_panel(Some(Panel::Rename), window, cx);
        self.rename_input.update(cx, |input, cx| {
            input.set_text(label, cx);
            input.focus(true, window, cx);
        });
    }

    pub(super) fn renaming_target(&self) -> Option<&Clip> {
        self.rename
            .as_ref()
            .filter(|_| self.saving_library)
            .map(|r| &r.clip)
    }

    fn confirm_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = &mut self.rename else {
            return;
        };
        if self.saving_library || self.exporting.is_some() || !matches!(request.ready, Some(Ok(_)))
        {
            return;
        }
        let old = request.clip.clone();
        let stem = self.rename_input.read(cx).text().to_owned();
        if !self.clips.contains(&old) {
            request.error =
                Some("This clip has changed. Refresh your library and try again.".into());
            cx.notify();
            return;
        }
        let Ok(destination) = rename_path(&old, &stem) else {
            return;
        };
        if destination == old.path || stem == caption(&self.clips.catalog, &old).0 {
            self.change_panel(None, window, cx);
            return;
        }
        let Some(Ok(target)) = request.ready.take() else {
            return;
        };
        let folder = self.snapshot.settings.folder.clone();
        let game = game_name(&self.clips.catalog, &old).map(str::to_owned);
        self.begin_library_edit();
        let player = self
            .editor
            .as_mut()
            .filter(|e| e.clip == old)
            .map(|e| e.stop_preview());
        self.request_previews(cx);
        let readers = [
            player,
            self.previews.wait_for_clip(&old),
            self.waveforms.closing(&old),
            self.hover.closing(),
        ];
        let cache = self.previews.disk.clone();
        let worker = cx.background_executor().spawn(async move {
            wait_for_release(readers)?;
            let store = Store::for_folder(&folder)?;
            let new = cache.rename(target, &stem)?;
            // The OS move is final, even if saving the star or game label
            // fails. Always reopen the editor at the new location.
            let metadata = store.renamed(&old, &new, game.as_deref());
            Ok((new, metadata))
        });
        window.focus(&self.panel_focus, cx);
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = worker.await;
            let _ = cx.update(|w, cx| {
                let _ = view.update(cx, |app, cx| app.finish_rename(result, w, cx));
            });
        })
        .detach();
    }

    fn finish_rename(
        &mut self,
        result: io::Result<(Clip, io::Result<Catalog>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saving_library = false;
        let Some(request) = self.rename.take() else {
            self.end_library_edit(false, cx);
            return;
        };
        let old = request.clip;
        let current = self.editor.as_mut().filter(|e| e.clip == old);
        match result {
            Ok((new, metadata)) => {
                if let Some(editor) = current {
                    editor.clip = new.clone();
                    editor.reopen(self.volume, self.muted, cx);
                }
                for (key, _) in &mut self.drafts {
                    if *key == old {
                        *key = new.clone();
                    }
                }
                let ok = metadata.is_ok();
                if old.path.parent() == Some(self.snapshot.settings.folder.as_path()) {
                    match metadata {
                        Ok(catalog) => self.clips.set_catalog(catalog),
                        Err(e) => {
                            let message = format!(
                                "Renamed the file, but couldn't save the favorite or game label. {e}"
                            );
                            if !self.connected {
                                crate::report(&message);
                            }
                            self.show(message, None, true, cx);
                            self.refresh_queued = true;
                        }
                    }
                    self.clips.replace(
                        &old,
                        Some(new.clone()),
                        &self.filter,
                        self.browse.oldest_first,
                    );
                    self.picks.renamed(&old, &new);
                    self.picks.retain(self.clips.iter());
                    self.previews.retain_clips(&self.clips.files, cx);
                    self.waveforms.retain_clips(&self.clips.files);
                    self.browse.cursor = self.clips.iter().position(|clip| *clip == new);
                    self.send(
                        Command::ClipRenamed {
                            old: old.path,
                            new: new.path,
                        },
                        cx,
                    );
                    if ok && self.browse.cursor.is_none() && self.editor.is_none() {
                        self.show("Clip renamed. Clear filters to see it.", None, false, cx);
                    }
                }
                self.change_panel(None, window, cx);
                self.end_library_edit(ok, cx);
            }
            Err(error) => {
                if let Some(editor) = current {
                    editor.reopen(self.volume, self.muted, cx);
                }
                if !self.connected {
                    crate::report(&format!("Could not rename the clip. {error}"));
                }
                self.rename = Some(Rename {
                    _preflight: self.prepare_rename(old.clone(), cx),
                    clip: old,
                    ready: None,
                    error: Some(error.to_string()),
                });
                self.rename_input
                    .update(cx, |input, cx| input.focus(true, window, cx));
                self.request_previews(cx);
                self.end_library_edit(false, cx);
            }
        }
    }

    pub(super) fn rename_dialog(&self, cx: &mut Context<Self>) -> Div {
        let Some(request) = &self.rename else {
            return div();
        };
        let input = self.rename_input.read(cx).text();
        let clip = &request.clip;
        let path = rename_path(clip, input);
        let busy = self.saving_library;
        let error = match &request.ready {
            Some(Err(e)) => Some(e.to_string()),
            _ => request
                .error
                .clone()
                .or_else(|| path.as_ref().err().map(ToString::to_string)),
        };
        let changed = path.as_ref().is_ok_and(|p| p != &clip.path)
            && input != caption(&self.clips.catalog, clip).0;
        // The previous attempt may have hit a transient lock or collision.
        // Retry the exact same text once the file check succeeds again.
        let ready = matches!(request.ready, Some(Ok(_))) && changed && !busy;
        let label = if busy {
            "Renaming…"
        } else if request.error.is_some() {
            "Try again"
        } else {
            "Rename"
        };
        let name = clip
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let extension = input
            .as_bytes()
            .last_chunk::<4>()
            .is_some_and(|s| s.eq_ignore_ascii_case(b".mp4"));
        let backdrop = div()
            .id("rename-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(SCRIM))
            .on_click(cx.listener(|app, _, w, cx| app.change_panel(None, w, cx)));
        let field = row()
            .id("edit-clip-name")
            .h(px(38.))
            .px(px(11.))
            .rounded(px(5.))
            .bg(rgb(WELL))
            .border_1()
            .border_color(rgb(GUIDES))
            .when(!busy, |r| r.child(self.rename_input.clone()))
            .when(busy, |r| {
                r.child(div().min_w(px(0.)).truncate().child(input.to_owned()))
            })
            .when(!extension, |r| r.child(muted(".mp4")));
        let note = if let Some(error) = error {
            muted(error).text_color(rgb(ALERT))
        } else {
            muted("Renames the MP4 on disk. Renamed clips are excluded from automatic cleanup.")
        };
        let cancel = action("cancel-rename", "Cancel", false)
            .child("Cancel")
            .on_click(cx.listener(|app, _, w, cx| app.change_panel(None, w, cx)));
        let confirm = action("confirm-rename", label, true)
            .child(label)
            .when(!ready, |r| r.tab_stop(false).opacity(0.47).cursor_default())
            .when(ready, |r| {
                r.on_click(cx.listener(|app, _, w, cx| app.confirm_rename(w, cx)))
            });
        let controls = row()
            .justify_end()
            .gap(px(9.))
            .mt(px(5.))
            .when(!busy, |r| r.child(cancel))
            .child(confirm);
        let dialog = column()
            .id("rename-dialog")
            .track_focus(&self.panel_focus)
            .tab_group()
            .role(Role::Dialog)
            .aria_label("Rename clip")
            .occlude()
            .w(px(446.))
            .p(px(22.))
            .gap(px(13.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .rounded(px(9.))
            .shadow_lg()
            .child(title("Rename clip").text_size(px(19.)))
            .child(
                muted(name.clone())
                    .truncate()
                    .id("old-clip-name")
                    .tooltip(hint(name)),
            )
            .child(field)
            .child(note)
            .child(controls);
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .child(backdrop)
            .child(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rapid_stars_preserve_distinct_files_and_the_final_choice() {
        let file = |name: &str| Clip {
            path: name.into(),
            name: name.into(),
            bytes: 9,
            modified: std::time::UNIX_EPOCH,
            identity: None,
        };
        let first = file("first.mp4");
        let second = file("second.mp4");
        let mut changes = Favorites {
            writing: vec![(first.clone(), true)],
            ..Default::default()
        };
        assert_eq!(changes.choice(&first), Some(true));
        changes.set(second.clone(), true);
        changes.set(first.clone(), false);
        changes.set(second.clone(), false);
        changes.set(second.clone(), true);
        assert_eq!(changes.pending.len(), 2);
        assert_eq!(changes.choice(&first), Some(false));
        assert_eq!(changes.choice(&second), Some(true));
        let mut replacement = first;
        replacement.bytes += 1;
        assert_eq!(changes.choice(&replacement), None);
    }
}
