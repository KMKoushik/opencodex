use crate::{State, composer::review::Comment, theme::*};
use rune::{El, Key, KeyEvent, TextEdit, TextStyle, Tx, col, row, text_input};
use rune_kit::{CodeEditor, GutterPhase, Kit, syntax::lang_for_path};
use serde_json::json;
use std::collections::HashMap;
mod markdown;
mod notes;
mod readonly;
pub use markdown::markdown_view;
pub use readonly::ReadOnly;

const MAX: usize = 2 * 1024 * 1024;
const ROW: f32 = 20.4;
type File = (String, String);
#[derive(Default)]
pub struct Edits {
    visible: Option<File>,
    drafts: HashMap<File, Draft>,
    width: f32,
    height: f32,
    find: Option<Find>,
    discard: bool,
    notes: notes::Notes,
}
pub struct Draft {
    text: TextEdit,
    version: String,
    crlf: bool,
    revision: u64,
    saving: bool,
    stale: bool,
    error: Option<String>,
    markdown: bool,
    preview: bool,
    starts: std::cell::OnceCell<Vec<usize>>,
    rendered: std::cell::OnceCell<markdown::Index>,
    nested: std::cell::OnceCell<Option<crate::chat::images::Nested>>,
}
impl Draft {
    pub fn new(src: &str, version: String, path: &str) -> Self {
        let crlf = src.contains("\r\n");
        let mut text = if crlf {
            TextEdit::new(src.replace("\r\n", "\n"))
        } else {
            TextEdit::new(src)
        };
        text.set_selection(0, 0);
        let markdown = matches!(
            path.rsplit('.')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str(),
            "md" | "mdown" | "markdown" | "mdx"
        ) && src.encode_utf16().count() <= 200_000;
        Self {
            text: text.with_input_budget(rune::InputBudget::utf16(MAX)),
            crlf,
            version,
            markdown,
            preview: markdown,
            starts: Default::default(),
            rendered: Default::default(),
            nested: Default::default(),
            revision: 0,
            saving: false,
            stale: false,
            error: None,
        }
    }
}
impl Edits {
    pub fn dirty(&self, dir: &str, path: &str) -> bool {
        self.drafts
            .iter()
            .any(|((d, p), draft)| p == path && d == dir && draft.revision != 0)
    }
    pub fn visible_version(&self) -> Option<&str> {
        Some(&self.drafts[self.visible.as_ref()?].version)
    }
    pub fn saving(&self) -> bool {
        self.visible.as_ref().is_some_and(|k| self.drafts[k].saving)
    }
    pub fn retain_unsaved(&mut self, message: &str) -> bool {
        let d = self.current();
        if d.revision == 0 {
            return false;
        }
        d.preview = false;
        d.error = Some(message.to_owned());
        true
    }
    pub fn active(&self) -> bool {
        self.visible.is_some()
    }
    pub fn hide(&mut self) {
        self.notes = Default::default();
        self.find = None;
        self.discard = false;
        if let Some(key) = self.visible.take()
            && self.drafts[&key].revision == 0
            && !self.drafts[&key].saving
        {
            self.drafts.remove(&key);
        }
    }
    pub fn start(&mut self, dir: String, path: String, draft: Draft) {
        let key = (dir, path);
        if let Some(old) = self.drafts.get_mut(&key) {
            if old.revision != 0 || old.saving {
                old.stale = old.version != draft.version;
            } else if old.version != draft.version {
                *old = draft;
                self.find = None
            }
        } else {
            self.drafts.insert(key.clone(), draft);
        }
        self.visible = Some(key);
    }
    pub fn resume(&mut self, dir: String, path: String) {
        let key = (dir, path);
        if let Some(d) = self.drafts.get_mut(&key) {
            d.preview = false;
            self.visible = Some(key)
        }
    }
    fn current(&mut self) -> &mut Draft {
        self.drafts.get_mut(self.visible.as_ref().unwrap()).unwrap()
    }
    pub fn markdown(&self) -> Option<&str> {
        let d = &self.drafts[self.visible.as_ref()?];
        d.preview.then_some(&d.text.text)
    }
}

#[derive(Default)]
struct Find {
    query: TextEdit,
    ranges: Vec<std::ops::Range<usize>>,
    rendered: Vec<Vec<std::ops::Range<usize>>>,
    dirty: bool,
    index: usize,
}
impl Find {
    fn advance(&mut self, delta: isize) -> bool {
        let n = self.count().min(2000);
        if n == 0 {
            return false;
        }
        self.index = (self.index as isize + delta).rem_euclid(n as isize) as usize;
        true
    }
    fn highlights(&self, t: Theme) -> impl Iterator<Item = rune::TextHighlight> + '_ {
        self.ranges
            .iter()
            .take(2000)
            .enumerate()
            .map(move |(i, r)| {
                rune::TextHighlight::new(
                    r.clone(),
                    t.warning.alpha(if i == self.index { 0.45 } else { 0.15 }),
                )
            })
    }
    fn count(&self) -> usize {
        self.ranges.len() + self.rendered.len()
    }
    fn search_source(&mut self, text: &str, caret: usize) {
        self.dirty = false;
        self.ranges.clear();
        let q = &self.query.text;
        if !q.is_empty()
            && q.len() <= 128 * 1024
            && let Ok(re) = regex::RegexBuilder::new(&regex::escape(q))
                .case_insensitive(true)
                .size_limit(1024 * 1024)
                .build()
        {
            self.ranges
                .extend(re.find_iter(text).take(2001).map(|m| m.range()))
        }
        self.index = self
            .ranges
            .iter()
            .take(2000)
            .position(|r| r.start >= caret)
            .unwrap_or(0)
    }
}
impl State {
    fn save_file(&mut self) {
        let Some(key) = self.edits.visible.clone() else {
            return;
        };
        let draft = self.edits.current();
        if draft.saving || draft.revision == 0 {
            return;
        }
        draft.saving = true;
        draft.error = None;
        let revision = draft.revision;
        let (directory, path) = key.clone();
        let version = draft.version.clone();
        let crlf = draft.crlf;
        let text = draft.text.text.clone();
        self.request(
            move |api| {
                let text = if crlf {
                    text.replace("\r\n", "\n").replace('\n', "\r\n")
                } else {
                    text
                };
                if text.len() > MAX {
                    return Err("Keep this document under 2 MiB.".into());
                }
                let v = api.save_file(
                    json!({"directory":directory,"path":path,"text":text,"version":version}),
                )?;
                v["version"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "No file version returned".into())
            },
            move |s, res| {
                let Some(d) = s.edits.drafts.get_mut(&key) else {
                    return;
                };
                d.saving = false;
                match res {
                    Err(e) => d.error = Some(e),
                    Ok(version) => {
                        s.stream.files.changed(Some(&key.0), Some(&key.1));
                        d.version = version;
                        d.stale = false;
                        if revision == d.revision {
                            d.revision = 0;
                            if s.edits.visible.as_ref() != Some(&key) {
                                s.edits.drafts.remove(&key);
                            }
                        }
                        if s.edits.visible.as_ref() == Some(&key) {
                            s.sync_source_notes()
                        }
                    }
                }
            },
        )
    }
    fn discard(&mut self) {
        if self.edits.current().saving {
            return;
        }
        if let Some(key) = self.edits.visible.take() {
            self.edits.drafts.remove(&key);
        }
        self.reload_file()
    }
    fn comment_lines(&mut self, lines: Option<(usize, usize)>, tx: &mut Tx) {
        self.edits.find = None;
        let Some(key @ (dir, path)) = &self.edits.visible else {
            return;
        };
        let d = &self.edits.drafts[key];
        let mut target = Comment::file(dir, path, None);
        if !d.preview {
            let (first, last) = lines.unwrap_or_else(|| {
                let start = d.text.anchor.min(d.text.focus);
                let end = d.text.anchor.max(d.text.focus);
                let starts = d.starts();
                let line = |byte| starts.partition_point(|&offset| offset <= byte) - 1;
                (line(start), line(end.saturating_sub(1).max(start)))
            });
            let Some(quote) = d.quote(first, last) else {
                return;
            };
            target = target
                .source_lines(dir, path, &d.version, first, last)
                .quoted(quote.into())
        }
        self.comment(target, tx)
    }
    fn file_search(&mut self, tx: &mut Tx) {
        if let Some(code) = self.apps.code_mut() {
            return code.search(tx);
        }
        let Some(key) = &self.edits.visible else {
            return;
        };
        let Some(find) = &mut self.edits.find else {
            return;
        };
        let d = &self.edits.drafts[key];
        if d.preview {
            find.rendered = d.index().rendered.find(
                &d.text.text,
                &find.query.text,
                rune_kit::Case::Insensitive,
            );
            find.rendered.truncate(2001);
            find.index = 0;
        } else {
            find.search_source(&d.text.text, d.text.anchor.min(d.text.focus));
        }
        self.file_step(0, tx)
    }
    pub fn refresh_file_find(&mut self) -> bool {
        let Some(f) = &mut self.edits.find else {
            return false;
        };
        if !f.dirty {
            return false;
        }
        let d = &self.edits.drafts[self.edits.visible.as_ref().unwrap()];
        f.search_source(&d.text.text, d.text.focus);
        true
    }
    fn file_step(&mut self, delta: isize, tx: &mut Tx) {
        if let Some(code) = self.apps.code_mut() {
            return code.step(delta, tx);
        }
        self.refresh_file_find();
        let Some(f) = &mut self.edits.find else {
            return;
        };
        if !f.advance(delta) {
            return;
        }
        if let Some(hit) = f.rendered.get(f.index).and_then(|v| v.first()) {
            let byte = hit.start;
            self.edits.current().index().reveal(byte, tx);
            return;
        }
        let r = f.ranges[f.index].clone();
        let (width, height) = (self.edits.width, self.edits.height);
        self.edits.current().select_match(r, width, height, tx)
    }
    fn close_file_find(&mut self, tx: &mut Tx) {
        if let Some(code) = self.apps.code_mut() {
            code.find = None;
            return tx.focus("input", false);
        }
        self.edits.find = None;
        if self.edits.markdown().is_some() {
            tx.focus("file-markdown", false)
        } else {
            tx.focus("input", false)
        }
    }
    pub fn editor_key(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        let app = self.apps.code_mut().is_some();
        if (!app && (!self.edits.active() || self.board.title.is_some()))
            || self.settings.active()
            || tx.focused() == Some("review-editor")
            || tx.focus_within("composer")
            || (e.mods.ctrl && e.mods.cmd)
        {
            return false;
        }
        let finding = self.active_find().is_some();
        match e.key {
            Key::Command('s') if !app => self.save_file(),
            Key::Command('m') if !app && e.mods.shift => self.comment_lines(None, tx),
            Key::Command('f') => {
                if !app {
                    self.edits.notes.editing = true;
                }
                self.active_find().get_or_insert_with(Default::default);
                tx.focus_when_shown("file-find", true)
            }
            Key::Escape if finding => self.close_file_find(tx),
            Key::Command('g') | Key::Function(3) if finding => {
                self.file_step(if e.mods.shift { -1 } else { 1 }, tx)
            }
            Key::Enter if finding && tx.focused() == Some("file-find") => {
                self.file_step(if e.mods.shift { -1 } else { 1 }, tx)
            }
            _ => return false,
        }
        true
    }
    fn active_find(&mut self) -> &mut Option<Find> {
        match self.apps.code_mut() {
            Some(code) => &mut code.find,
            None => &mut self.edits.find,
        }
    }
}
impl Draft {
    fn select_match(&mut self, r: std::ops::Range<usize>, width: f32, height: f32, tx: &mut Tx) {
        self.text.set_selection(r.start, r.end);
        let line = self.starts().partition_point(|&i| i <= r.start) - 1;
        let col = self.text.text[self.starts()[line]..r.start].chars().count();
        tx.instant();
        tx.scroll_to_y("scroll", (line as f32 * ROW - height / 2.).max(0.));
        let x = col as f32 * 7.5;
        let end = x + (r.len().min(128) as f32) * 7.5;
        tx.scroll_to_x(
            "scroll-x",
            if end <= width - 80. {
                0.
            } else {
                (x - 100.).max(0.)
            },
        )
    }
}
pub fn toolbar(s: &State, t: Theme, mut bar: El) -> El {
    let d = &s.edits.drafts[s.edits.visible.as_ref().unwrap()];
    if d.markdown {
        let mut modes = row().padding(2.).gap(2.).radius(7.).fill(t.under);
        for (preview, key, title, icon) in [
            (false, "source", "Edit source", &glyph::SourceCode),
            (true, "preview", "Preview Markdown", &glyph::View),
        ] {
            let mut control = t.icon(key, title, icon);
            if preview == d.preview {
                control = control.fill(t.hover)
            } else if !d.saving {
                control = control.on_press(move |s: &mut State| {
                    let d = s.edits.current();
                    if !d.preview && d.text.text.encode_utf16().count() > 200_000 {
                        d.error = Some("This Markdown document is too large to preview.".into());
                        return;
                    }
                    d.preview = preview;
                    s.edits.find = None;
                    s.sync_source_notes()
                })
            }
            modes = modes.child(control)
        }
        bar = bar.child(modes);
    }
    if d.preview {
        return bar.child(
            t.icon("file-comment", "Comment", &glyph::BubbleChatQuestion)
                .on_press(|s: &mut State, tx: &mut Tx| s.comment_lines(None, tx)),
        );
    }
    bar = notes::toggle(s, t, bar).child(
        t.icon(
            "file-comment",
            "Comment on selection  ⇧⌘M",
            &glyph::BubbleChatQuestion,
        )
        .on_press(|s: &mut State, tx: &mut Tx| s.comment_lines(None, tx)),
    );
    let enabled = d.revision != 0 && !d.saving;
    if d.revision != 0 {
        bar = bar.child(
            label(
                if d.saving {
                    "Saving…"
                } else {
                    "Unsaved edits"
                },
                11.,
                400.,
                t.muted,
            )
            .shrink(),
        );
    }
    let mut discard = t.icon("discard", "Discard edits", &glyph::Undo02);
    let mut save = t.icon("save-file", "Save file  ⌘S", &glyph::FloppyDisk);
    if enabled {
        discard = discard.on_press(|s: &mut State| s.edits.discard = true);
        save = save.on_press(State::save_file)
    } else {
        discard = discard.opacity(0.45);
        save = save.opacity(0.45)
    }
    bar.child(discard).child(save)
}
fn find_bar(t: Theme, f: &Find, preview: bool) -> El {
    let n = f.count();
    let title = if preview {
        "Find in document"
    } else {
        "Find in file"
    };
    let count = if n == 0 {
        "0 / 0".into()
    } else {
        format!(
            "{} / {}{}",
            f.index + 1,
            n.min(2000),
            if n > 2000 { "+" } else { "" }
        )
    };
    row()
        .w_full()
        .max_w(338.)
        .fill(t.elevated)
        .border(1., t.border)
        .radius(9.)
        .shadow(3., 9., t.shadow)
        .on_escape(State::close_file_find)
        .center_y()
        .gap(4.)
        .h(36.)
        .px(6.)
        .child(symbol(&glyph::Search01, 15., t.muted))
        .child(
            text_input(&f.query, TextStyle::new(13., 400.))
                .key("file-find")
                .label(title)
                .placeholder(title, t.muted)
                .color(t.ink)
                .w(0.)
                .grow(1.)
                .on_edit_opt(|s: &mut State| Some(&mut s.active_find().as_mut()?.query))
                .on_key_preview(State::editor_key)
                .on_submit(|s: &mut State, tx| s.file_step(1, tx))
                .on_input_change(State::file_search),
        )
        .child(label(&count, 12., 400., t.secondary))
        .child(
            t.icon("file-prev", "Previous match", &glyph::ArrowUp02)
                .on_press(|s: &mut State, tx: &mut Tx| s.file_step(-1, tx)),
        )
        .child(
            t.icon("file-next", "Next match", &glyph::ArrowDown01)
                .on_press(|s: &mut State, tx: &mut Tx| s.file_step(1, tx)),
        )
        .child(
            t.icon("file-find-close", "Close find", &glyph::Cancel01)
                .on_press(State::close_file_find),
        )
}
pub fn discard_dialog(s: &State, t: Theme) -> Option<El> {
    if !s.edits.discard {
        return None;
    }
    let (_, path) = s.edits.visible.as_ref()?;
    let keep = |s: &mut State| s.edits.discard = false;
    let dialog = col()
        .key("discard-dialog")
        .label("Discard file edits?")
        .modal(true, keep)
        .w_full()
        .max_w(440.)
        .padding(20.)
        .gap(12.)
        .radius(15.)
        .fill(t.elevated)
        .border(1., t.border)
        .shadow(5., 18., t.shadow)
        .child(
            row()
                .w_full()
                .center_y()
                .child(label("Discard file edits?", 16., 600., t.ink))
                .child(spacer())
                .child(
                    t.icon("close-discard", "Close", &glyph::Cancel01)
                        .on_press(keep),
                ),
        )
        .child(
            rune::text(format!(
                "Replace your unsaved edits to {path} with the latest loaded disk version?"
            ))
            .w_full()
            .wrap_anywhere()
            .font(TextStyle::new(14., 400.).lh(20.))
            .color(t.secondary),
        )
        .child(
            row()
                .w_full()
                .gap(8.)
                .child(
                    t.button("keep-editing", "Keep editing")
                        .child(label("Keep editing", 13., 500., t.ink))
                        .on_press(keep),
                )
                .child(
                    t.button("confirm-discard", "Discard edits")
                        .fill(t.ink)
                        .child(label("Discard edits", 13., 500., t.surface))
                        .on_press(State::discard),
                ),
        );
    Some(
        col()
            .absolute(0., 0.)
            .w_full()
            .h_full()
            .padding(16.)
            .center()
            .fill(rune::Color::srgb(0).alpha(0.64))
            .child(dialog),
    )
}
pub fn view(s: &State, t: Theme) -> El {
    let key = s.edits.visible.as_ref().unwrap();
    let d = &s.edits.drafts[key];
    let mut out = col().w_full().h(0.).grow(1.);
    let limit = d.revision == 0 && s.edits.drafts.len() > 8;
    let notice = if limit {
        Some("Save or discard an open edit before editing another file (8-file limit).")
    } else if d.stale {
        Some(
            "The disk version changed. Your unsaved edits are kept here. Copy them or discard to load the new version.",
        )
    } else {
        d.error.as_deref()
    };
    if let Some(msg) = notice {
        out = out.child(
            rune::text(msg.to_owned())
                .w_full()
                .wrap()
                .font(TextStyle::new(12., 400.))
                .padding(8.)
                .color(if d.stale { t.muted } else { t.error }),
        )
    }
    if s.edits.notes.showing() {
        return out.child(notes::view(s, t));
    }
    let mut field = CodeEditor::new(&d.text)
        .key("file-editor")
        .label(format!("File contents: {}", key.1))
        .language_opt(lang_for_path(&key.1).map(str::to_owned))
        .plain()
        .style(TextStyle::new(12., 400.).mono().lh(ROW))
        .height(s.edits.height.max(40.))
        .caret_color(t.ink)
        .read_only(limit || s.edits.discard)
        .on_key(State::editor_key)
        .on_edit(|s: &mut State| &mut s.edits.current().text)
        .on_change(|s: &mut State, tx| {
            let d = s.edits.current();
            d.revision += 1;
            d.starts.take();
            d.rendered.take();
            d.nested.take();
            d.error = None;
            s.edits.notes.invalidate();
            s.panel.files.pin_edit();
            if let Some(f) = &mut s.edits.find {
                f.ranges.clear();
                f.index = 0;
                f.dirty = !f.query.text.is_empty();
            }
            tx.follow_edge()
        })
        .on_gutter_press(|s: &mut State, g, tx| {
            if g.phase == GutterPhase::Up {
                s.comment_lines(
                    Some((g.line.min(g.anchor_line), g.line.max(g.anchor_line))),
                    tx,
                )
            }
            true
        });
    for &(first, last, _) in &s.edits.notes.items {
        field = field.gutter_line_fill(
            rune_kit::code_editor::GutterLineFill::new(first, last).left_bar(2., t.accent),
        )
    }
    if let Some(f) = &s.edits.find {
        field = field.text_highlights(f.highlights(t))
    }
    out = out.child(
        col()
            .key("editor-viewport")
            .w_full()
            .h(0.)
            .grow(1.)
            .clip_rounded(0.)
            .on_layout_tx(|s: &mut State, [_, _, w, h], _| {
                s.edits.width = w;
                s.edits.height = h
            })
            .child(field.build(&Kit::neutral(t.dark))),
    );
    if let Some(f) = &s.edits.find {
        out = out.child(
            col()
                .absolute(0., 8.)
                .w_full()
                .px(10.)
                .items_end()
                .child(find_bar(t, f, false)),
        )
    }
    out
}
