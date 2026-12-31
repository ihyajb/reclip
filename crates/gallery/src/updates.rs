//! A quiet gallery reminder, the update dialog and links to the release page.
use gpui::{Context, Div, Role, Window, div, prelude::*, px, rgb, rgba};
use reclip_core::{
    Command, State, VERSION,
    updates::{CheckStatus, Install, RELEASES_PAGE, Release, UpdateInfo},
};

use crate::{Gallery, Panel, theme::*};

fn github_link(id: &'static str, label: &'static str, url: String) -> Button {
    control(id, label)
        .h(px(30.))
        .px(px(7.))
        .hover(|s| s.bg(rgb(BORDER)))
        .child(label)
        .child(icon(Icon::Reveal, 15.).text_color(rgb(MUTED)))
        .tooltip(hint(url.clone()))
        .on_click(move |_, _, cx| cx.open_url(&url))
}

/// The release a confirmation is about, and the panel to go back to.
pub struct Request {
    release: Release,
    back: Option<Panel>,
}

/// What the user needs to know about an update that is under way.
fn progress(updates: &UpdateInfo) -> Option<String> {
    let version = updates.available.as_ref().map(|r| r.version().to_string());
    let name = version.map_or("the update".into(), |v| format!("Reclip {v}"));
    Some(match &updates.install {
        Install::Downloading(percent) => format!("Downloading {name}… {percent}%"),
        Install::Restarting => format!("Restarting to install {name}…"),
        Install::Failed(reason) => reason.clone(),
        _ if updates.holding => "Checking for updates before recording…".into(),
        _ => return None,
    })
}

impl Gallery {
    pub fn update_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let updates = &self.snapshot.updates;
        let release = if updates.active() {
            updates.available.clone()
        } else {
            Some(self.snapshot.update_reminder()?.clone())
        };
        let failed = matches!(updates.install, Install::Failed(_));
        let label = progress(updates).or_else(|| {
            let release = release.as_ref()?;
            Some(format!("Reclip {} is available", release.version()))
        })?;
        let (glyph, color) = if failed {
            (Icon::Alert, ALERT)
        } else {
            (Icon::Info, MUTED)
        };
        let waiting = updates.holding || updates.installing();
        let restarting = updates.install == Install::Restarting;
        let mut banner = row()
            .h(px(38.))
            .px(px(12.))
            .gap(px(8.))
            .flex_shrink_0()
            .bg(rgb(HOVER))
            .child(icon(glyph, 16.).text_color(rgb(color)))
            .child(
                control("update-details", label.clone())
                    .flex_shrink(1.)
                    .min_w(px(0.))
                    .h(px(28.))
                    .tooltip(hint(if failed {
                        label.clone()
                    } else {
                        "Update settings".into()
                    }))
                    .child(
                        figures(label)
                            .min_w(px(0.))
                            .truncate()
                            .when(failed, |d| d.text_color(rgb(ALERT))),
                    )
                    .on_click(
                        cx.listener(|app, _, w, cx| app.change_panel(Some(Panel::Updates), w, cx)),
                    ),
            )
            .child(spacer());
        if waiting {
            return Some(banner.when(!restarting, |b| b.child(self.cancel_update(cx))));
        }
        if let Some(release) = &release {
            if updates.install == Install::Portable {
                banner = banner.child(github_link(
                    "open-release",
                    "View on GitHub",
                    release.page(),
                ));
            } else {
                banner = banner
                    .child(github_link("open-release", "What’s new", release.page()))
                    .child(self.update_button("install-update", release, cx).h(px(28.)));
            }
        }
        // A failure goes away for good. A release stays quiet until the next.
        let command = match release {
            Some(release) if !failed => Command::DismissUpdate(release),
            _ => Command::CancelUpdate,
        };
        let hint = if failed {
            "Close"
        } else {
            "Dismiss until the next release"
        };
        Some(
            banner.child(
                small("dismiss-update", hint, Icon::Close)
                    .on_click(cx.listener(move |app, _, _, cx| app.send(command.clone(), cx))),
            ),
        )
    }

    fn cancel_update(&self, cx: &mut Context<Self>) -> Button {
        let label = if self.snapshot.updates.holding {
            "Skip and record"
        } else {
            "Cancel"
        };
        action("cancel-update", label, false)
            .h(px(28.))
            .child(label)
            .on_click(cx.listener(|app, _, _, cx| app.send(Command::CancelUpdate, cx)))
    }

    fn update_button(&self, id: &'static str, release: &Release, cx: &mut Context<Self>) -> Button {
        let label = if matches!(self.snapshot.updates.install, Install::Failed(_)) {
            "Try again"
        } else {
            "Update"
        };
        let release = release.clone();
        action(id, label, true)
            .child(label)
            .tooltip(hint("Closes and reopens Reclip, even while recording"))
            .on_click(cx.listener(move |app, _, w, cx| app.ask_update(release.clone(), w, cx)))
    }

    fn ask_update(&mut self, release: Release, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_some() || self.deletion.is_some() || self.saving_library {
            return;
        }
        if self.exporting.is_some() {
            self.show(
                "Finish or cancel the export before updating.",
                None,
                false,
                cx,
            );
            return;
        }
        let back = self.panel.filter(|panel| panel.is_settings());
        self.change_panel(Some(Panel::Update), window, cx);
        self.update = Some(Request { release, back });
    }

    pub fn update_dialog(&self, cx: &mut Context<Self>) -> Div {
        let Some(request) = &self.update else {
            return div();
        };
        let recording = match &self.snapshot.state {
            State::Recording { game, .. } | State::Starting { game } => Some(game.clone()),
            _ => None,
        };
        let close = |app: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            let back = app.update.as_ref().and_then(|request| request.back);
            app.change_panel(back, w, cx);
        };
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .child(
                div()
                    .id("update-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(SCRIM))
                    .on_click(cx.listener(move |app, _, w, cx| close(app, w, cx))),
            )
            .child(
                column()
                    .id("confirm-update")
                    .track_focus(&self.panel_focus)
                    .tab_group()
                    .role(Role::AlertDialog)
                    .aria_label("Update Reclip")
                    .occlude()
                    .w(px(438.))
                    .p(px(22.))
                    .gap(px(13.))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .rounded(px(9.))
                    .shadow_lg()
                    .child(
                        title(format!("Update to Reclip {}?", request.release.version()))
                            .text_size(px(19.)),
                    )
                    .when_some(recording, |dialog, game| {
                        dialog.child(
                            row()
                                .gap(px(10.))
                                .text_color(rgb(ALERT))
                                .child(icon(Icon::Alert, 17.).text_color(rgb(ALERT)))
                                .child(
                                    div()
                                        .min_w(px(0.))
                                        .truncate()
                                        .child(format!("Recording {game} now")),
                                ),
                        )
                    })
                    .child(muted(
                        "Reclip downloads the update, then closes and reopens by itself. This stops the app even if it’s recording. Save any replay you want to keep first.",
                    ))
                    .child(
                        row()
                            .justify_end()
                            .mt(px(6.))
                            .gap(px(9.))
                            .child(
                                action("not-now", "Not now", false)
                                    .child("Not now")
                                    .on_click(cx.listener(move |app, _, w, cx| close(app, w, cx))),
                            )
                            .child(
                                action("update-now", "Update and restart", true)
                                    .child("Update and restart")
                                    .on_click(cx.listener(move |app, _, w, cx| {
                                        if let Some(request) = &app.update {
                                            let release = request.release.clone();
                                            app.send(Command::InstallUpdate(release), cx);
                                        }
                                        close(app, w, cx);
                                    })),
                            ),
                    ),
            )
    }

    pub fn updates_panel(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        let updates = &self.snapshot.updates;
        let enabled = self.snapshot.settings.update_reminders;
        let installed = updates.install != Install::Portable;
        let auto = installed && self.snapshot.settings.auto_update;
        let busy = updates.holding || updates.installing();
        let checking = updates.status == CheckStatus::Checking;
        let (status, color) = check_label(updates, enabled || auto);
        let action_label = if checking { "Checking…" } else { "Check now" };
        let checked = updates
            .last_checked
            .as_ref()
            .map(|when| format!("Last checked {when}"))
            .unwrap_or_else(|| {
                if env!("CARGO_PKG_VERSION_PRE").is_empty() {
                    "This build checks for stable releases only.".into()
                } else {
                    "This build checks for previews and stable releases.".into()
                }
            });
        let gap = if compact { 14. } else { 22. };
        column()
            .id("updates")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px(px(24.))
            .py(px(gap))
            .gap(px(gap))
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(12.))
                    .child(icon(Icon::Logo, 34.))
                    .child(
                        column()
                            .gap(px(3.))
                            .child(title("Reclip").text_size(px(18.)))
                            .child(muted(format!("{} version {VERSION}", if installed { "Installed" } else { "Portable" }))),
                    )
                    .child(spacer())
                    .child(
                        action("check-for-updates", action_label, false)
                            .child(icon(Icon::Refresh, 15.))
                            .child(action_label)
                            .tooltip(hint("Check GitHub for a newer release"))
                            .when(checking, |b| b.opacity(0.6).tab_stop(false).cursor(gpui::CursorStyle::Arrow))
                            .when(!checking, |b| b.on_click(cx.listener(|app, _, _, cx| app.send(Command::CheckForUpdates, cx)))),
                    ),
            )
            .child(rule())
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(12.))
                    .child(
                        column()
                            .min_w(px(0.))
                            .gap(px(5.))
                            .child(title(status).text_color(rgb(color)).truncate())
                            .child(muted(checked)),
                    )
                    .child(spacer())
                    .when_some(updates.available.as_ref(), |r, release| {
                        let label = if installed { "What’s new" } else { "View on GitHub" };
                        r.child(github_link("release-page", label, release.page()))
                            .when(installed && !busy, |r| {
                                r.child(self.update_button("update-reclip", release, cx))
                            })
                    })
                    .when(busy && updates.install != Install::Restarting, |r| {
                        r.child(self.cancel_update(cx))
                    }),
            )
            .child(rule())
            .child(
                column()
                    .flex_shrink_0()
                    .gap(px(5.))
                    .child(
                        checkbox("update-reminders", "Update reminders", enabled)
                            .h(px(24.))
                            .hover(|s| s.text_color(rgb(MUTED)))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.send(Command::SetUpdateReminders(!enabled), cx)
                            })),
                    )
                    .child(
                        muted(reminders_note(enabled, auto))
                        .pl(px(22.))
                        .line_height(px(19.)),
                    ),
            )
            .child(rule())
            .child(
                column()
                    .flex_shrink_0()
                    .gap(px(5.))
                    .child(
                        checkbox("auto-update", "Update when Reclip opens", auto)
                            .h(px(24.))
                            .when(installed, |b| {
                                b.hover(|s| s.text_color(rgb(MUTED)))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.send(Command::SetAutoUpdate(!auto), cx)
                                    }))
                            })
                            .when(!installed, |b| {
                                b.opacity(0.5)
                                    .tab_stop(false)
                                    .cursor(gpui::CursorStyle::Arrow)
                            }),
                    )
                    .child(
                        muted(if installed {
                            "Install a newer release as soon as Reclip opens, before anything records. Reclip never closes by itself later on."
                        } else {
                            "Only for the installed version. This is a portable copy."
                        })
                        .pl(px(22.))
                        .line_height(px(19.)),
                    ),
            )
            .child(rule())
            .child(
                column()
                    .flex_shrink_0()
                    .gap(px(8.))
                    .child(
                        row()
                            .child(title("How to update"))
                            .child(spacer())
                            .child(github_link("all-releases", "GitHub releases", RELEASES_PAGE.into())),
                    )
                    .child(
                        muted(if installed {
                            "Update downloads the new setup from GitHub, checks that it’s genuine and restarts Reclip. If the new version doesn’t start, this one comes back. Your settings and clips stay in place."
                        } else {
                            "Download Reclip-Setup.exe from GitHub for one-click updates. To stay portable, download the ZIP, quit Reclip from the tray and replace both programs. Your settings and clips stay in place."
                        })
                        .line_height(px(19.)),
                    ),
            )
    }
}

fn reminders_note(enabled: bool, auto: bool) -> &'static str {
    if enabled {
        "Check GitHub once a day while idle. Show new releases in the gallery and tray."
    } else if auto {
        "Reminders are off. Reclip still checks GitHub daily while idle and downloads updates for the next start."
    } else {
        "Automatic checks and reminders are off. You can still use Check now."
    }
}

fn check_label(updates: &UpdateInfo, enabled: bool) -> (String, u32) {
    if let Some(text) = progress(updates) {
        let failed = matches!(updates.install, Install::Failed(_));
        return (text, if failed { ALERT } else { TEXT });
    }
    match updates.status {
        CheckStatus::Checking => ("Checking GitHub…".into(), MUTED),
        CheckStatus::Failed => ("Couldn’t check GitHub. Try again later.".into(), ALERT),
        CheckStatus::RateLimited => (
            "GitHub’s request limit was reached. Try again later.".into(),
            ALERT,
        ),
        CheckStatus::Idle => {
            if let Some(release) = &updates.available {
                (format!("Reclip {} is available", release.version()), GOOD)
            } else if updates.last_checked.is_some() {
                ("No newer release found".into(), TEXT)
            } else if enabled {
                ("Waiting for the first check".into(), TEXT)
            } else {
                ("Manual checks only".into(), TEXT)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reminders_and_startup_updates_can_independently_trigger_checks() {
        let updates = UpdateInfo::default();
        for (reminders, auto) in [(true, true), (false, true), (true, false), (false, false)] {
            let automatic = reminders || auto;
            assert_eq!(
                reminders_note(reminders, auto).contains("GitHub"),
                automatic
            );
            assert_eq!(
                check_label(&updates, automatic).0 == "Manual checks only",
                !automatic
            );
        }
    }

    #[test]
    fn an_update_under_way_is_described_before_the_last_check() {
        let mut updates = UpdateInfo {
            available: Release::parse("v9.1.0"),
            ..Default::default()
        };
        assert!(progress(&updates).is_none() && !updates.active());
        updates.holding = true;
        assert!(progress(&updates).unwrap().starts_with("Checking"));
        updates.install = Install::Downloading(42);
        assert_eq!(progress(&updates).unwrap(), "Downloading Reclip 9.1.0… 42%");
        updates.holding = false;
        updates.install = Install::Failed("Offline".into());
        assert_eq!(check_label(&updates, true), ("Offline".into(), ALERT));
        assert!(updates.active() && !updates.installing());
        updates.install = Install::Ready;
        assert!(!updates.active());
        assert_eq!(check_label(&updates, true).1, GOOD);
    }
}
