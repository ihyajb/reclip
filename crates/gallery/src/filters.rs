//! Filter the scan already in memory. Games and actual recording days get
//! virtual lists so a long history costs one screen of controls to display.
use crate::{
    ClipList, Gallery, Library, Panel,
    collection::Date,
    search_box::search_box,
    sliders::Scrollbar,
    text_input::{InputEvent, TextInput},
    theme::*,
};
use gpui::{
    Context, Div, Entity, Role, ScrollStrategy, Toggled, Window, div, prelude::*, px, rgb, rgba,
    uniform_list,
};

const DATES: [Date; 5] = [
    Date::All,
    Date::Today,
    Date::Yesterday,
    Date::Week,
    Date::Month,
];

impl Gallery {
    pub(super) fn search_field(window: &mut Window, cx: &mut Context<Self>) -> Entity<TextInput> {
        let input = cx.new(|cx| TextInput::new("Search clips or games", cx));
        cx.subscribe_in(
            &input,
            window,
            |app, field, event, window, cx| match event {
                InputEvent::Changed => {
                    let query = field.read(cx).text();
                    if app.filter.query != query {
                        app.filter.query = query.to_owned();
                        app.previews.set_searching(true);
                        let delay = cx
                            .background_executor()
                            .timer(std::time::Duration::from_millis(110));
                        app.typing = Some(cx.spawn(async move |view, cx| {
                            delay.await;
                            let _ = view.update(cx, |app, _| app.previews.set_searching(false));
                        }));
                        app.refilter(cx);
                    }
                }
                InputEvent::Cancel => {
                    field.update(cx, |i, cx| i.set_text(String::new(), cx));
                    window.focus(&app.focus, cx);
                }
                InputEvent::Submit => {
                    if let Some(first) = app.clips.get(0).cloned() {
                        window.focus(&app.focus, cx);
                        app.open_clip(&first, cx);
                    }
                }
            },
        )
        .detach();
        input
    }

    pub(super) fn refilter(&mut self, cx: &mut Context<Self>) {
        self.stop_hover(cx);
        self.clips.filter(&self.filter, self.browse.oldest_first);
        self.picks.retain(self.clips.iter());
        self.browse.cursor = None;
        self.browse.return_to = None;
        self.sidebar = ClipList::default();
        // Preserve the intersection with the previous viewport while the
        // reset scroll handle measures its first frame.
        self.library = Library {
            rows: 0..self.library.rows.len().min(self.clips.len()),
            ..Default::default()
        };
        self.request_previews(cx);
        cx.notify();
    }

    fn reset_filters(&mut self, cx: &mut Context<Self>) {
        self.filter = Default::default();
        self.search
            .update(cx, |i, cx| i.set_text(String::new(), cx));
        self.locate_filters();
        self.refilter(cx);
    }

    pub(super) fn filter_bar(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let starred = self.filter.favorites;
        let count = self.filter.count();
        let wide = width >= 1010.;
        row()
            .min_w(px(0.))
            .ml(px(if wide { 16. } else { 4. }))
            .gap(px(7.))
            .child(
                search_box("search-box", &self.search, wide.then_some("Ctrl+F"), cx)
                    .w(px((width * 0.268).clamp(202., 392.))),
            )
            .child(
                control("filters", "Filter by game or date")
                    .h(px(34.))
                    .px(px(9.))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .when(count > 0, |b| b.bg(rgb(HOVER)))
                    .tooltip(hint("Filter by game or date"))
                    .child(icon(Icon::Filter, 17.).text_color(rgb(if count > 0 {
                        TEXT
                    } else {
                        MUTED
                    })))
                    .when(wide, |r| r.child("Filters"))
                    .when(count > 0, |r| r.child(figures(count.to_string())))
                    .on_click(
                        cx.listener(|app, _, w, cx| app.change_panel(Some(Panel::Filters), w, cx)),
                    ),
            )
            .child(
                control("favorites", "Show favorites only")
                    .role(Role::CheckBox)
                    .aria_toggled(if starred {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .h(px(34.))
                    .px(px(9.))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .when(starred, |b| b.bg(rgb(HOVER)))
                    .tooltip(hint(if starred {
                        "Show all clips"
                    } else {
                        "Show favorites only"
                    }))
                    .child(
                        icon(
                            if starred {
                                Icon::StarFilled
                            } else {
                                Icon::Star
                            },
                            16.,
                        )
                        .text_color(rgb(if starred {
                            ALERT
                        } else {
                            MUTED
                        })),
                    )
                    .when(wide, |r| r.child("Favorites"))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.filter.favorites = !app.filter.favorites;
                        app.refilter(cx);
                    })),
            )
    }

    pub(super) fn no_matches(&self, cx: &mut Context<Self>) -> Div {
        let favorites = self.filter.favorites && self.clips.usage.favorites == 0;
        column()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(
                title(if favorites {
                    "No favorites yet"
                } else {
                    "No matching clips"
                })
                .text_size(px(19.)),
            )
            .child(muted(if favorites {
                "Click the star on a clip to save it here."
            } else {
                "Try another game, filename or recording date."
            }))
            .child(
                action("reset-filters", "Clear all filters", false)
                    .mt(px(7.))
                    .child("Clear all filters")
                    .on_click(cx.listener(|app, _, w, cx| {
                        app.reset_filters(cx);
                        w.focus(&app.focus, cx);
                    })),
            )
    }

    pub(super) fn active_filters(&self, inset: f32, cx: &mut Context<Self>) -> Div {
        let choice = |id, picture: Option<gpui::AnyElement>, label: String| {
            control(id, format!("Remove {label} filter"))
                .px(px(9.))
                .gap(px(7.))
                .h(px(28.))
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(BORDER))
                .hover(|s| s.bg(rgb(HOVER)))
                .children(picture)
                .child(div().min_w(px(0.)).max_w(px(245.)).truncate().child(label))
                .child(icon(Icon::Close, 14.).text_color(rgb(MUTED)))
        };
        row()
            .flex_shrink_0()
            .px(px(inset))
            .gap(px(8.))
            .pb(px(15.))
            .when_some(self.filter.game.clone(), |r, game| {
                r.child(
                    choice("clear-game", Some(self.game_icon(&game, 15.)), game).on_click(
                        cx.listener(|app, _, _, cx| {
                            app.filter.game = None;
                            app.refilter(cx)
                        }),
                    ),
                )
            })
            .when(self.filter.date != Date::All, |r| {
                r.child(
                    choice("clear-date", None, self.filter.date.label()).on_click(cx.listener(
                        |app, _, _, cx| {
                            app.filter.date = Date::All;
                            app.refilter(cx)
                        },
                    )),
                )
            })
            .child(
                control("clear-all", "Clear all filters")
                    .text_color(rgb(MUTED))
                    .px(px(8.))
                    .h(px(28.))
                    .hover(|s| s.text_color(rgb(TEXT)))
                    .child("Clear all")
                    .on_click(cx.listener(|app, _, _, cx| app.reset_filters(cx))),
            )
    }

    pub(super) fn locate_filters(&mut self) {
        let game = self
            .filter
            .game
            .as_ref()
            .and_then(|s| self.clips.games.iter().position(|(g, _)| s == g))
            .map_or(0, |i| i + 1);
        self.game_filters
            .scroll_to_item(game, ScrollStrategy::Nearest);
        let date = match self.filter.date {
            Date::On(day) => self
                .clips
                .dates
                .iter()
                .position(|(d, _)| day == *d)
                .map(|i| i + DATES.len()),
            choice => DATES.iter().position(|d| *d == choice),
        };
        self.date_filters
            .scroll_to_item(date.unwrap_or(0), ScrollStrategy::Nearest);
    }

    fn game_option(&self, index: usize, cx: &mut Context<Self>) -> Button {
        let (game, count) = if index == 0 {
            (None, self.clips.files.len())
        } else {
            let (g, n) = &self.clips.games[index - 1];
            (Some(g.clone()), *n)
        };
        let label = game.clone().unwrap_or_else(|| "All games".into());
        let picture = match &game {
            Some(game) => self.game_icon(game, 18.),
            None => icon(Icon::Grid, 18.)
                .text_color(rgb(MUTED))
                .into_any_element(),
        };
        option(
            ("by-game", index),
            Some(picture),
            label,
            Some(count),
            self.filter.game == game,
        )
        .on_click(cx.listener(move |app, _, _, cx| {
            app.filter.game = game.clone();
            app.refilter(cx);
        }))
    }

    fn date_option(&self, index: usize, cx: &mut Context<Self>) -> Button {
        let (date, count) = if let Some(date) = DATES.get(index) {
            (*date, None)
        } else {
            let (d, n) = self.clips.dates[index - DATES.len()];
            (Date::On(d), Some(n))
        };
        option(
            ("by-day", index),
            None,
            date.label(),
            count,
            self.filter.date == date,
        )
        .on_click(cx.listener(move |app, _, _, cx| {
            app.filter.date = date;
            app.refilter(cx);
        }))
    }

    pub(super) fn filters_dialog(&self, height: f32, cx: &mut Context<Self>) -> Div {
        let games = uniform_list(
            "games-filter",
            self.clips.games.len() + 1,
            cx.processor(|app, rows: std::ops::Range<usize>, _, cx| {
                rows.map(|i| app.game_option(i, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.game_filters)
        .with_decoration(Scrollbar::new(&self.game_filters, cx))
        .flex_1()
        .w_full();
        let dates = uniform_list(
            "dates-filter",
            self.clips.dates.len() + DATES.len(),
            cx.processor(|app, rows: std::ops::Range<usize>, _, cx| {
                rows.map(|i| app.date_option(i, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.date_filters)
        .with_decoration(Scrollbar::new(&self.date_filters, cx))
        .flex_1()
        .w_full();
        let n = self.clips.len();
        let show = match n {
            0 => "Done".into(),
            1 => "Show 1 clip".into(),
            _ => format!("Show {n} clips"),
        };
        let head = |label| title(label).mb(px(10.)).ml(px(9.)).flex_shrink_0();
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .child(
                div()
                    .id("filter-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(SCRIM))
                    .on_click(cx.listener(|app, _, w, cx| app.change_panel(None, w, cx))),
            )
            .child(
                column()
                    .id("filter-dialog")
                    .track_focus(&self.panel_focus)
                    .tab_group()
                    .role(Role::Dialog)
                    .aria_label("Filter clips")
                    .occlude()
                    .w(px(590.))
                    .h(px((height - 48.).clamp(322., 474.)))
                    .rounded(px(9.))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .shadow_lg()
                    .child(
                        row()
                            .h(px(56.))
                            .flex_shrink_0()
                            .pl(px(21.))
                            .pr(px(13.))
                            .child(title("Filter clips").text_size(px(19.)))
                            .child(spacer())
                            .child(small("close-filters", "Close (Esc)", Icon::Close).on_click(
                                cx.listener(|app, _, w, cx| app.change_panel(None, w, cx)),
                            )),
                    )
                    .child(rule())
                    .child(
                        row()
                            .flex_1()
                            .min_h(px(0.))
                            .py(px(16.))
                            .px(px(12.))
                            .gap(px(13.))
                            .child(
                                column()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .h_full()
                                    .child(head("Game"))
                                    .child(games),
                            )
                            .child(div().w(px(1.)).h_full().bg(rgb(BORDER)))
                            .child(
                                column()
                                    .w(px(217.))
                                    .h_full()
                                    .child(head("Recording date"))
                                    .child(dates),
                            ),
                    )
                    .child(rule())
                    .child(
                        row()
                            .px(px(21.))
                            .h(px(64.))
                            .gap(px(14.))
                            .flex_shrink_0()
                            .child(
                                checkbox("star-filter", "Favorites only", self.filter.favorites)
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.filter.favorites = !app.filter.favorites;
                                        app.refilter(cx);
                                    })),
                            )
                            .child(spacer())
                            .when(n == 0, |r| r.child(muted("No matches")))
                            .when(self.filter.active(), |r| {
                                r.child(
                                    control("reset-all", "Clear all filters")
                                        .px(px(7.))
                                        .h(px(32.))
                                        .hover(|s| s.bg(rgb(HOVER)))
                                        .child("Clear all")
                                        .on_click(
                                            cx.listener(|app, _, _, cx| app.reset_filters(cx)),
                                        ),
                                )
                            })
                            .child(
                                action("apply-filter", show.clone(), true)
                                    .child(show)
                                    .on_click(
                                        cx.listener(|app, _, w, cx| app.change_panel(None, w, cx)),
                                    ),
                            ),
                    ),
            )
    }
}

fn option(
    id: (&'static str, usize),
    picture: Option<gpui::AnyElement>,
    label: String,
    count: Option<usize>,
    selected: bool,
) -> Button {
    control(id, label.clone())
        .role(Role::RadioButton)
        .aria_toggled(if selected {
            Toggled::True
        } else {
            Toggled::False
        })
        .h(px(35.))
        .w_full()
        .pl(px(9.))
        .pr(px(15.))
        .when(selected, |r| r.bg(rgb(TINT)))
        .when(!selected, |r| r.hover(|s| s.bg(rgb(HOVER))))
        .children(picture)
        .child(div().flex_1().min_w(px(0.)).truncate().child(label))
        .when_some(count, |r, n| {
            r.child(muted(n.to_string()).text_size(px(12.)))
        })
        .child(icon(Icon::Check, 15.).when(!selected, |i| i.invisible()))
}
