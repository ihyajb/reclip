//! The search box above the clips, and the same box as a filter for a list in
//! the settings. A list only has to say which text its rows match.
use gpui::{App, Context, Entity, MouseButton, Window, prelude::*, px, rgb};

use crate::{
    Gallery, Panel,
    text_input::{InputEvent, TextInput},
    theme::*,
};

/// `shortcut` appears while the box is empty.
pub fn search_box(
    id: &'static str,
    input: &Entity<TextInput>,
    shortcut: Option<&'static str>,
    cx: &App,
) -> Button {
    let empty = input.read(cx).text().is_empty();
    let (field, cleared) = (input.clone(), input.clone());
    row()
        .id(id)
        .h(px(34.))
        .min_w(px(146.))
        .gap(px(8.))
        .pl(px(10.))
        .pr(px(4.))
        .rounded(px(6.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .hover(|s| s.border_color(rgb(0x606060)))
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
            field.update(cx, |input, cx| input.focus(false, w, cx));
            cx.stop_propagation();
        })
        .child(icon(Icon::Search, 16.).text_color(rgb(MUTED)))
        .child(input.clone())
        .when_some(shortcut.filter(|_| empty), |r, keys| {
            r.child(
                figures(keys)
                    .text_color(rgb(GUIDES))
                    .mr(px(6.))
                    .text_size(px(11.)),
            )
        })
        .when(!empty, |r| {
            r.child(
                small("clear-query", "Clear search", Icon::Close)
                    .size(px(26.))
                    .on_click(move |_, w, cx| {
                        cleared.update(cx, |i, cx| {
                            i.set_text(String::new(), cx);
                            i.focus(false, w, cx)
                        })
                    }),
            )
        })
}

/// Words can match in any order, like the clip search.
pub fn matching<T>(rows: &[T], query: &str, text: impl Fn(&T) -> String) -> Vec<usize> {
    let query = query.to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    let found = |row: &T| {
        words.is_empty() || {
            let text = text(row).to_lowercase();
            words.iter().all(|word| text.contains(word))
        }
    };
    let rows = rows.iter().enumerate();
    rows.filter_map(|(index, row)| found(row).then_some(index))
        .collect()
}

impl Panel {
    /// Settings with a list that can be filtered.
    pub fn has_filter(self) -> bool {
        matches!(self, Panel::Games | Panel::Windows)
    }
}

impl Gallery {
    pub fn list_filter_field(window: &mut Window, cx: &mut Context<Self>) -> Entity<TextInput> {
        let input = cx.new(|cx| TextInput::new("Filter by name or program", cx));
        cx.subscribe_in(
            &input,
            window,
            |app, field, event, window, cx| match event {
                InputEvent::Changed => {
                    // Clearing it can come with a jump to a new game.
                    if !field.read(cx).text().is_empty() {
                        for list in [&app.games_scroll, &app.windows_scroll] {
                            list.scroll_to_item(0, gpui::ScrollStrategy::Top);
                        }
                    }
                    cx.notify();
                }
                InputEvent::Cancel if field.read(cx).text().is_empty() => {
                    app.change_panel(None, window, cx)
                }
                InputEvent::Cancel => app.clear_list_filter(cx),
                InputEvent::Submit => {}
            },
        )
        .detach();
        input
    }

    pub fn list_filter_box(&self, cx: &App) -> Button {
        search_box("list-filter", &self.list_filter, Some("Ctrl+F"), cx)
    }

    pub fn clear_list_filter(&mut self, cx: &mut Context<Self>) {
        self.list_filter
            .update(cx, |input, cx| input.set_text(String::new(), cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_filter_matches_words_in_any_order_and_keeps_the_rows_in_place() {
        let rows = [
            "Counter-Strike 2 cs2.exe",
            "Rust RustClient.exe",
            "POSTAL 4",
        ];
        let find = |query| matching(&rows, query, |row| row.to_string());
        assert_eq!(find("  "), [0, 1, 2]);
        assert_eq!(find("EXE"), [0, 1]);
        assert_eq!(find("cs2 strike"), [0]);
        assert_eq!(find("postal"), [2]);
        assert!(find("rust postal").is_empty());
    }
}
