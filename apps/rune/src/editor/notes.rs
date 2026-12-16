use super::*;
use crate::composer::review;
use rune::{GrowthSpec, ScrollSpec};

// CodeEditor owns the actual text, selection, syntax and undo stack. Show
// block widgets in a virtual projection while reviewing, never by inserting
// padding characters or comment text into that buffer.
#[derive(Default)]
pub(super) struct Notes {
    pub(super) items: Vec<(usize, usize, Option<usize>)>,
    pub(super) editing: bool,
    invalid: bool,
    version: u64,
}
impl Notes {
    pub(super) fn showing(&self) -> bool {
        !self.editing && !self.items.is_empty()
    }
    pub(super) fn invalidate(&mut self) {
        self.invalid |= !self.items.is_empty();
        self.items.clear()
    }
}
impl Draft {
    pub(super) fn starts(&self) -> &[usize] {
        self.starts.get_or_init(|| {
            std::iter::once(0)
                .chain(self.text.text.match_indices('\n').map(|(i, _)| i + 1))
                .collect()
        })
    }
    fn lines(&self, first: usize, last: usize) -> Option<&str> {
        let starts = self.starts();
        let start = *starts.get(first)?;
        starts.get(last)?;
        let end = starts.get(last + 1).map_or(self.text.text.len(), |v| v - 1);
        self.text.text.get(start..end)
    }
    pub(super) fn quote(&self, first: usize, last: usize) -> Option<&str> {
        let text = self.lines(first, last)?;
        if text.len() <= 8000 {
            return Some(text);
        }
        let mut units = 0;
        for (i, ch) in text.char_indices() {
            units += ch.len_utf16();
            if units > 8000 {
                return Some(&text[..i]);
            }
        }
        Some(text)
    }
}
impl Edits {
    pub fn pending_note(&self) -> bool {
        self.notes.showing() && self.notes.items.iter().any(|(_, _, id)| id.is_none())
    }
}
impl State {
    pub fn sync_source_notes(&mut self) {
        let Some(key) = self.edits.visible.as_ref() else {
            return;
        };
        let d = &self.edits.drafts[key];
        let notes = if d.preview || d.stale {
            Vec::new()
        } else {
            review::source_annotations(self, &key.0, &key.1, &d.version, |a, b, q| {
                d.quote(a, b) == Some(q)
            })
        };
        let pending = notes.iter().any(|(_, _, id)| id.is_none());
        let state = &mut self.edits.notes;
        state.items = notes;
        state.invalid = false;
        state.version += 1;
        if pending {
            state.editing = false;
            self.edits.find = None
        }
    }
    pub fn reveal_note(&self, tx: &mut Tx) {
        if let Some((_, line, _)) = self
            .edits
            .notes
            .items
            .iter()
            .find(|(_, _, id)| id.is_none())
        {
            tx.scroll_center_in_instant("source-review", format!("source-line-{line}"))
        }
    }
    fn edit_source(&mut self, line: usize, offset: Option<f32>, tx: &mut Tx) {
        if self.edits.pending_note() || !self.edits.active() {
            return;
        }
        self.edits.notes.editing = true;
        let height = self.edits.height;
        let d = self.edits.current();
        if let Some(x) = offset
            && let Some(text) = d.lines(line, line)
        {
            let col = (x / 7.25).round().max(0.) as usize;
            let byte =
                d.starts()[line] + text.char_indices().nth(col).map_or(text.len(), |(i, _)| i);
            d.text.set_selection(byte, byte);
        }
        tx.focus_when_shown_in("file-editor", "input", false);
        tx.scroll_to_y("scroll", (line as f32 * ROW - height * 0.4).max(0.))
    }
}
pub(super) fn toggle(s: &State, t: Theme, bar: El) -> El {
    let n = &s.edits.notes;
    if n.items.is_empty() && !n.invalid || s.edits.pending_note() {
        return bar;
    }
    let review = n.showing();
    let title = if review { "Edit" } else { "Review" };
    bar.child(
        t.button("toggle-notes", title)
            .px(6.)
            .h(26.)
            .child(label(title, 12., 450., t.secondary))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if review {
                    let line = s.edits.notes.items.first().map_or(0, |v| v.1);
                    s.edit_source(line, None, tx)
                } else {
                    s.sync_source_notes();
                    if let Some((_, line, _)) = s.edits.notes.items.first() {
                        s.edits.notes.editing = false;
                        s.edits.find = None;
                        tx.scroll_center_in_instant("source-review", format!("source-line-{line}"))
                    }
                }
            }),
    )
}
pub(super) fn view(s: &State, t: Theme) -> El {
    let key = s.edits.visible.as_ref().unwrap();
    let d = &s.edits.drafts[key];
    let count = d.starts().len();
    let gutter = 30. + count.to_string().len() as f32 * 7.25;
    col()
        .key("source-review")
        .label(format!("File contents: {}", key.1))
        .w_full()
        .h(0.)
        .grow(1.)
        .py(4.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows(
                    count,
                    ROW,
                    |_: &State, i| format!("source-line-{i}").into(),
                    move |s: &State, i| {
                        let Some(key) = s.edits.visible.as_ref() else {
                            return col();
                        };
                        let d = &s.edits.drafts[key];
                        let Some(line) = d.lines(i, i) else {
                            return col();
                        };
                        let mut number = row()
                            .w(gutter)
                            .h(ROW)
                            .center_y()
                            .pr(21.)
                            .child(spacer())
                            .child(label(&(i + 1).to_string(), 12., 400., t.muted));
                        if !s.edits.pending_note() {
                            number = number
                                .key(format!("comment-line-{i}"))
                                .role("button")
                                .label("Comment on line")
                                .hover_fill(t.hover)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    s.comment_lines(Some((i, i)), tx)
                                })
                        }
                        let body = crate::workbench::code_line(&key.1, line, t)
                            .font(TextStyle::new(12., 400.).mono().lh(ROW));
                        let body = if s.edits.pending_note() {
                            body
                        } else {
                            body.selectable(false)
                                .key(format!("edit-line-{i}"))
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    let x = tx.press_point().map(|p| p.x);
                                    s.edit_source(i, x, tx)
                                })
                        };
                        let mut contents = col()
                            .w_full()
                            .child(row().min_h(ROW).w_full().gap(8.).child(number).child(body));
                        for &(_, last, id) in &s.edits.notes.items {
                            if last != i {
                                continue;
                            }
                            let id = id.map_or_else(|| "pending".to_owned(), |id| id.to_string());
                            contents = contents.child(
                                col()
                                    .key(format!("source-note-{id}"))
                                    .pl(gutter + 8.)
                                    .pr(8.)
                                    .w_full()
                                    .child(review::diff_annotation(s, t, &id)),
                            )
                        }
                        contents
                    },
                )
                .virtual_rows_version((s.edits.notes.version, review::source_revision(s), t.dark)),
        )
}
