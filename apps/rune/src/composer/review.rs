use super::*;
use rune::{Cx, Key, KeyEvent, PopupItem, el, text};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Comment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    anchor: Option<DiffAnchor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    location: Option<SourceLocation>,
    label: String,
    source: String,
    file: bool,
    quote: String,
    text: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct SourceLocation {
    directory: String,
    path: String,
    version: String,
    first: usize,
    last: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_quote: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct DiffAnchor {
    directory: String,
    mode: String,
    signature: u64,
    old: bool,
    line: u32,
}
impl Comment {
    pub fn source_lines(
        mut self,
        directory: &str,
        path: &str,
        version: &str,
        first: usize,
        last: usize,
    ) -> Self {
        self.location = Some(SourceLocation {
            directory: directory.into(),
            path: path.into(),
            version: version.into(),
            first,
            last,
            source_quote: None,
        });
        self.lines(first + 1, last + 1)
    }
    pub fn preview_quote(mut self, source: &str, rendered: &str) -> Self {
        if let Some(at) = self.location.as_mut() {
            at.source_quote = Some(source.to_owned())
        }
        self.quoted(rendered.to_owned())
    }
    fn anchor_quote(&self) -> &str {
        self.location
            .as_ref()
            .and_then(|at| at.source_quote.as_deref())
            .unwrap_or(&self.quote)
    }
    pub fn anchored(
        mut self,
        dir: &str,
        mode: &str,
        signature: u64,
        at: rune_kit::diff::LineRef,
    ) -> Self {
        self.anchor = Some(DiffAnchor {
            directory: dir.into(),
            mode: mode.into(),
            signature,
            old: at.side == rune_kit::diff::Side::Old,
            line: at.line,
        });
        self
    }
    pub fn page(url: &str) -> Self {
        Self {
            label: url.to_owned(),
            source: format!("page {url}"),
            ..Default::default()
        }
    }
    fn group(&self) -> usize {
        if self.file {
            0
        } else if self.source.starts_with("Assistant response") {
            1
        } else {
            2
        }
    }
    pub fn response(key: &str) -> Self {
        let (id, index) = key.split_once(":text:").unwrap_or((key, "0"));
        Self {
            label: "Assistant response".into(),
            source: format!(
                "Assistant response ({id}, part {})",
                index.parse::<usize>().unwrap_or(0) + 1
            ),
            ..Default::default()
        }
    }
    pub fn file(directory: &str, path: &str, mode: Option<&str>) -> Self {
        let suffix = mode.map(|m| format!(" [{m} diff]")).unwrap_or_default();
        Self {
            label: path.into(),
            source: format!("{directory}/{path}{suffix}"),
            file: true,
            ..Default::default()
        }
    }
    pub fn quoted(mut self, quote: String) -> Self {
        self.quote = quote;
        self
    }
    pub fn lines(mut self, start: usize, end: usize) -> Self {
        let range = if start == end {
            format!(":{start}")
        } else {
            format!(":{start}-{end}")
        };
        self.label.push_str(&range);
        self.source.push_str(&range);
        self
    }
}
pub(super) struct Review {
    target: Comment,
    editor: Option<TextEdit>,
    index: Option<usize>,
    error: Option<String>,
    position: Option<[f32; 2]>,
    revision: u64,
}
impl Review {
    fn new(target: Comment, edit: bool) -> Self {
        Self {
            editor: edit.then(|| TextEdit::new(&target.text)),
            target,
            index: None,
            error: None,
            position: None,
            revision: 0,
        }
    }
}
// The gateway stores JS string offsets. Append ranges as we go, without
// rescanning the entire prompt (or splitting an emoji at a UTF-8 boundary).
pub(super) fn encode(out: &mut Value, own: &str, comments: &[Comment]) {
    if comments.is_empty() {
        out["text"] = json!(own);
        return;
    }
    let mut prompt = own.to_owned();
    let end = own.encode_utf16().count();
    let mut offset = end;
    let mut counts = [0, 0];
    let mut items = Vec::with_capacity(comments.len());
    for c in comments {
        let kind = if c.file { "Comment" } else { "Annotation" };
        let count = &mut counts[c.file as usize];
        *count += 1;
        let mut item = json!({"kind":kind.to_lowercase(),"label":c.label});
        let prefix = format!(
            "{}{kind} {count} on {}:\n",
            if prompt.is_empty() { "" } else { "\n\n" },
            c.source
        );
        prompt.push_str(&prefix);
        offset += prefix.encode_utf16().count();
        if !c.quote.is_empty() {
            let quoted = format!("> {}", c.quote.replace('\n', "\n> "));
            let start = offset;
            offset += quoted.encode_utf16().count();
            prompt.push_str(&quoted);
            item["quote"] = json!([start, offset]);
            if !c.text.is_empty() {
                prompt.push_str("\n\n");
                offset += 2
            }
        }
        if !c.text.is_empty() {
            let start = offset;
            offset += c.text.encode_utf16().count();
            prompt.push_str(&c.text);
            item["comment"] = json!([start, offset])
        }
        items.push(item)
    }
    out["text"] = Value::String(prompt);
    out["annotations"] = json!({"end":end,"items":items});
}
pub fn selectable(view: El, target: Comment) -> El {
    let menu = target.clone();
    view.selection_group(true)
        .on_selection_change(move |s: &mut State, change, _| {
            if change.dragging() || s.drafts.review.as_ref().is_some_and(|r| r.editor.is_some()) {
                return;
            }
            if let Some(selection) = change.selection()
                && !selection.text().trim().is_empty()
                && !selection.truncated()
            {
                s.drafts.review = Some(Review::new(
                    target.clone().quoted(selection.text().into()),
                    false,
                ))
            }
        })
        .selection_menu(
            |_: &State, _, menu| {
                menu.item(PopupItem::new("quote", "Quote"))
                    .item(PopupItem::new("comment", "Comment"))
            },
            move |s: &mut State, id, ctx, tx| {
                if matches!(id, "quote" | "comment") && !ctx.text().is_empty() {
                    s.drafts.review =
                        Some(Review::new(menu.clone().quoted(ctx.text().into()), false));
                    if id == "quote" {
                        s.save_review(tx)
                    } else {
                        s.edit_review(tx)
                    }
                }
            },
        )
}
impl State {
    pub fn preview_selection(&mut self, target: Comment) {
        if !self
            .drafts
            .review
            .as_ref()
            .is_some_and(|r| r.editor.is_some())
        {
            self.drafts.review = Some(Review::new(target, false))
        }
    }
    pub fn page_comment(
        &mut self,
        url: &str,
        title: &str,
        quote: String,
        comment: &str,
        image: Option<Vec<u8>>,
        tx: &mut Tx,
    ) {
        if self.drafts.review.is_some() {
            self.drafts.current.error =
                Some("Finish editing your comment before adding another.".into());
            return;
        }
        let kind = if url.starts_with("canvas:") {
            "canvas"
        } else {
            "page"
        };
        let suffix = if title.is_empty() {
            String::new()
        } else {
            format!(" (\"{title}\")")
        };
        let missing = image.is_none();
        let attached = image.is_some_and(|png| self.drafts.current.attach_page(png));
        let image_note = if attached {
            ", shown in the attached screenshot"
        } else {
            ""
        };
        let target = Comment {
            anchor: None,
            location: None,
            label: if title.is_empty() { url } else { title }.into(),
            source: format!("{kind} {url}{suffix}{image_note}"),
            file: false,
            quote,
            text: comment.into(),
        };
        self.drafts.review = Some(Review::new(target, false));
        self.save_review(tx);
        if let Some(r) = self.drafts.review.take() {
            if attached {
                self.drafts.current.files.pop();
            }
            self.drafts.current.error = r.error;
        } else if attached {
            self.thumbnails()
        } else if missing {
            self.drafts.current.attachment_error =
                Some("The comment was added, but its screenshot could not be captured.".into());
        }
    }
    pub fn comment(&mut self, target: Comment, tx: &mut Tx) {
        self.drafts.review = Some(Review::new(target, true));
        self.sync_annotations();
        self.reveal_note(tx);
        tx.focus_when_shown("review-editor", false)
    }
    fn edit_review(&mut self, tx: &mut Tx) {
        if let Some(r) = &mut self.drafts.review {
            r.editor = Some(TextEdit::new(&r.target.text));
            tx.focus_when_shown("review-editor", false)
        }
    }
    fn dismiss_review(&mut self, tx: &mut Tx) {
        self.drafts.review = None;
        self.clear_diff_selection();
        self.sync_annotations();
        tx.clear_text_selection()
    }
    fn save_review(&mut self, tx: &mut Tx) {
        let Some(r) = &mut self.drafts.review else {
            return;
        };
        if let Some(edit) = &r.editor {
            let value = edit.text.trim();
            if value.is_empty() {
                return;
            }
            if value.encode_utf16().count() > 8000 {
                r.error = Some("Keep comments under 8,000 characters.".into());
                return;
            }
            r.target.text = value.into()
        }
        let draft = &mut self.drafts.current;
        let mut comments = draft.comments.clone();
        if let Some(i) = r.index
            && i < comments.len()
        {
            comments[i] = r.target.clone()
        } else {
            comments.push(r.target.clone())
        }
        if comments.len() > 32 {
            r.error = Some("Send or remove a comment first (32-comment limit).".into());
            return;
        }
        let mut input = json!({});
        encode(&mut input, &draft.editor.text, &comments);
        if input["text"]
            .as_str()
            .unwrap_or_default()
            .encode_utf16()
            .count()
            > 200_000
        {
            r.error = Some("Send or shorten the draft before adding this comment.".into());
            return;
        }
        draft.comments = comments;
        draft.revision += 1;
        self.dismiss_review(tx);
        if self.panel.expanded() {
            self.panel.files.expanded_panel = false
        }
        tx.focus_when_shown(format!("draft-{}", self.drafts.key), false)
    }
    pub(super) fn review_key(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        if e.key == Key::Escape
            && self.drafts.review.is_none()
            && self.drafts.review_group.take().is_some()
        {
            return true;
        }
        let Some(r) = &self.drafts.review else {
            return false;
        };
        match e.key {
            Key::Escape => self.dismiss_review(tx),
            Key::Enter if r.editor.is_some() && (e.mods.cmd || e.mods.ctrl) => self.save_review(tx),
            _ => return false,
        }
        true
    }
}
fn docked(s: &State, r: &Review) -> bool {
    r.editor.is_some()
        && r.target.file
        && (r.index.is_none() && r.target.location.is_none() && r.target.anchor.is_none()
            || s.has_inline_diff_editor()
            || s.edits.pending_note())
        && s.panel.file_active()
}
pub fn file_editor(s: &State, t: Theme) -> Option<El> {
    let r = s.drafts.review.as_ref()?;
    docked(s, r).then(|| {
        col().w_full().padding(6.).child(review_panel(
            s,
            t,
            r,
            col()
                .key("file-review")
                .on_escape(State::dismiss_review)
                .w_full()
                .fill(t.surface)
                .border(1., t.border)
                .radius(10.),
        ))
    })
}
pub fn overlay(s: &State, t: Theme, cx: &Cx<State>, root: El) -> El {
    let Some(r) = &s.drafts.review else {
        return root;
    };
    if docked(s, r) {
        return root;
    }
    let (w, h) = cx.window_size();
    let width = if r.editor.is_some() {
        340.
    } else if r.target.file || s.chat.info["metadata"]["opencodexSideChat"].is_object() {
        166.
    } else {
        265.
    };
    let [x, y] = r.position.unwrap_or_else(|| {
        cx.selection_rects()
            .last()
            .map(|r| [r[0], r[1] + r[3] + 6.])
            .unwrap_or([(w - width) / 2., (h - 200.) / 2.])
    });
    let y = y
        .min(h - if r.editor.is_some() { 232. } else { 52. })
        .max(8.);
    let x = x.min(w - width - 8.).max(8.);
    let panel = col()
        .absolute(x, y)
        .w(width)
        .radius(11.)
        .fill(t.surface)
        .border(1., t.border)
        .shadow(5., 16., t.shadow)
        .key("review")
        .on_escape(State::dismiss_review)
        .on_layout_tx(move |s: &mut State, _, _| {
            if let Some(r) = &mut s.drafts.review {
                r.position = Some([x, y])
            }
        });
    root.child(
        el().absolute(0., 0.)
            .w_full()
            .h_full()
            .on_press(State::dismiss_review),
    )
    .child(review_panel(s, t, r, panel))
}
fn review_panel(s: &State, t: Theme, r: &Review, mut panel: El) -> El {
    if let Some(edit) = &r.editor {
        panel = panel
            .padding(10.)
            .gap(7.)
            .child(label(&r.target.label, 11., 400., t.secondary));
        if !r.target.quote.is_empty()
            && (!r.target.file
                || r.target
                    .location
                    .as_ref()
                    .is_some_and(|a| a.source_quote.is_some()))
        {
            panel = panel.child(
                col()
                    .key("review-excerpt")
                    .w_full()
                    .max_h(55.)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(
                        text(r.target.quote.clone())
                            .font(TextStyle::new(13., 400.).lh(20.))
                            .color(t.secondary)
                            .pl(10.)
                            .w_full()
                            .wrap_anywhere(),
                    ),
            )
        }
        panel = panel
            .child(
                text_input(edit, TextStyle::new(13., 400.).lh(20.))
                    .key("review-editor")
                    .label("Review comment")
                    .placeholder("What should change?", t.muted)
                    .color(t.ink)
                    .w_full()
                    .min_h(64.)
                    .max_h(200.)
                    .input_budget(rune::InputBudget::utf16(8000))
                    .wrap()
                    .return_inserts_newline(true)
                    .on_input_key(State::review_key)
                    .on_submit(State::save_review)
                    .on_input_change(|s: &mut State, _| {
                        if let Some(r) = &mut s.drafts.review {
                            r.revision += 1;
                            r.error = None;
                        }
                    })
                    .on_edit_opt(|s: &mut State| s.drafts.review.as_mut()?.editor.as_mut()),
            )
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(4.)
                    .child(
                        label("Send with your next message", 11., 400., t.muted)
                            .w(0.)
                            .grow(1.)
                            .wrap(),
                    )
                    .child(
                        t.button("cancel-comment", "Cancel")
                            .child(label("Cancel", 12., 500., t.secondary))
                            .on_press(State::dismiss_review),
                    )
                    .child(
                        t.button(
                            "save-comment",
                            if r.index.is_some() {
                                "Save"
                            } else {
                                "Add comment"
                            },
                        )
                        .fill(if edit.text.trim().is_empty() {
                            t.muted
                        } else {
                            t.ink
                        })
                        .child(label(
                            if r.index.is_some() {
                                "Save"
                            } else {
                                "Add comment"
                            },
                            12.,
                            500.,
                            t.surface,
                        ))
                        .on_press(State::save_review),
                    ),
            )
    } else {
        let mut actions = row().w_full().center_y().h(38.).px(4.);
        actions = actions
            .child(
                t.button("quote", "Quote")
                    .child(label("Quote", 12., 500., t.ink))
                    .on_press(State::save_review),
            )
            .child(
                t.button("comment", "Comment")
                    .child(label("Comment", 12., 500., t.ink))
                    .on_press(State::edit_review),
            );
        if !r.target.file && !s.chat.info["metadata"]["opencodexSideChat"].is_object() {
            actions = actions.child(
                t.button("ask-side", "Ask in side chat")
                    .child(label("Ask in side chat", 12., 500., t.ink))
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        if let Some(r) = s.drafts.review.take() {
                            tx.clear_text_selection();
                            s.ask_side(Some(r.target.quote))
                        }
                    }),
            )
        }
        panel = panel.child(actions)
    }
    if let Some(e) = &r.error {
        panel = panel.child(label(e, 12., 400., t.error).wrap())
    }
    panel
}
pub(super) fn chips(s: &State, t: Theme) -> El {
    let mut groups = row().key("review-groups").w_full().scroll_x().gap(6.);
    for (i, name) in ["Review comments", "Chat quotes", "Page comments"]
        .into_iter()
        .enumerate()
    {
        let n = s
            .drafts
            .current
            .comments
            .iter()
            .filter(|c| c.group() == i)
            .count();
        if n == 0 {
            continue;
        }
        groups = groups.child(
            t.button(&format!("reviews-{i}"), &format!("{name} {n}"))
                .h(27.)
                .radius(14.)
                .border(1., t.hover)
                .child(symbol(&glyph::BubbleChatQuestion, 14., t.secondary))
                .child(label(name, 12., 450., t.secondary))
                .child(label(&n.to_string(), 11., 500., t.muted))
                .on_press(move |s: &mut State| {
                    s.drafts.review_group = (s.drafts.review_group != Some(i)).then_some(i)
                }),
        )
    }
    let Some(group) = s.drafts.review_group else {
        return groups;
    };
    let mut out = col()
        .w_full()
        .key("comments")
        .gap(4.)
        .max_h(136.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    for (i, c) in s.drafts.current.comments.iter().enumerate() {
        if c.group() != group {
            continue;
        }
        let summary = if c.text.is_empty() { &c.quote } else { &c.text };
        out = out.child(
            row()
                .w_full()
                .center_y()
                .fill(t.hover)
                .radius(8.)
                .child(
                    t.button(&format!("review-{i}"), &c.label)
                        .w(0.)
                        .grow(1.)
                        .h(34.)
                        .child(symbol(&glyph::BubbleChatQuestion, 14., t.secondary))
                        .child(label(&c.label, 11., 500., t.secondary).max_w(117.))
                        .child(
                            label(summary.lines().next().unwrap_or_default(), 12., 400., t.ink)
                                .w(0.)
                                .grow(1.),
                        )
                        .on_press(move |s: &mut State, tx: &mut Tx| s.edit_comment(i, tx)),
                )
                .child(
                    t.icon(
                        &format!("remove-comment-{i}"),
                        "Remove comment",
                        &glyph::Cancel01,
                    )
                    .on_press(move |s: &mut State| s.remove_comment(i)),
                ),
        )
    }
    col().w_full().gap(5.).child(out).child(groups)
}

impl State {
    fn remove_comment(&mut self, i: usize) {
        let draft = &mut self.drafts.current;
        if i >= draft.comments.len() {
            return;
        }
        draft.comments.remove(i);
        draft.revision += 1;
        if let Some(r) = &mut self.drafts.review
            && let Some(index) = r.index
        {
            match index.cmp(&i) {
                std::cmp::Ordering::Equal => self.drafts.review = None,
                std::cmp::Ordering::Greater => r.index = Some(index - 1),
                _ => {}
            }
        }
        self.sync_annotations()
    }
    fn edit_comment(&mut self, i: usize, tx: &mut Tx) {
        let Some(c) = self.drafts.current.comments.get(i) else {
            return;
        };
        let mut review = Review::new(c.clone(), true);
        review.index = Some(i);
        self.drafts.review = Some(review);
        self.sync_annotations();
        self.reveal_note(tx);
        tx.focus_when_shown("review-editor", false)
    }
}
pub fn source_annotations(
    s: &State,
    dir: &str,
    path: &str,
    version: &str,
    mut matches: impl FnMut(usize, usize, &str) -> bool,
) -> Vec<(usize, usize, Option<usize>)> {
    let pending = s.drafts.review.as_ref().filter(|r| r.editor.is_some());
    let slot = |c: &Comment| {
        let at = c.location.as_ref()?;
        (at.directory == dir
            && at.path == path
            && at.version == version
            && at.first <= at.last
            && at.last < usize::MAX)
            .then_some((at.first, at.last))
    };
    let mut notes = vec![];
    for (i, c) in s.drafts.current.comments.iter().enumerate() {
        if pending.is_some_and(|r| r.index == Some(i)) {
            continue;
        }
        if let Some((first, last)) = slot(c)
            && matches(first, last, c.anchor_quote())
        {
            notes.push((first, last, Some(i)))
        }
    }
    if let Some(r) = pending
        && let Some((first, last)) = slot(&r.target)
        && matches(first, last, r.target.anchor_quote())
    {
        notes.push((first, last, None))
    }
    notes
}
pub fn source_revision(s: &State) -> Option<(u64, usize, usize, Option<&str>)> {
    let r = s.drafts.review.as_ref()?;
    let e = r.editor.as_ref()?;
    Some((r.revision, e.anchor, e.focus, r.error.as_deref()))
}
impl State {
    pub fn sync_annotations(&mut self) {
        self.sync_source_notes();
        self.sync_diff_annotations()
    }
}
pub fn diff_annotations(
    s: &State,
    dir: &str,
    mode: &str,
    signature: u64,
) -> Vec<rune_kit::diff::Annotation> {
    use rune_kit::diff::{Annotation, LineRef, Side};
    let annotation = |c: &Comment, id: String| {
        let a = c.anchor.as_ref()?;
        (a.directory == dir && a.mode == mode && a.signature == signature).then(|| {
            Annotation::new(
                0,
                LineRef::new(if a.old { Side::Old } else { Side::New }, a.line),
                id,
            )
        })
    };
    let mut annotations = s
        .drafts
        .current
        .comments
        .iter()
        .enumerate()
        .filter_map(|(i, c)| annotation(c, i.to_string()))
        .collect::<Vec<_>>();
    if let Some(r) = &s.drafts.review
        && r.editor.is_some()
        && let Some(pending) = annotation(&r.target, "pending".into())
    {
        if let Some(i) = r.index {
            let id = i.to_string();
            annotations.retain(|n| n.id != id);
        }
        annotations.push(pending)
    }
    annotations
}
pub fn diff_annotation(s: &State, t: Theme, id: &str) -> El {
    if id == "pending" {
        return file_editor(s, t).unwrap_or_else(el);
    }
    let Some((i, c)) = id
        .parse::<usize>()
        .ok()
        .and_then(|i| Some((i, s.drafts.current.comments.get(i)?)))
    else {
        return el();
    };
    col().w_full().padding(6.).child(
        row()
            .w_full()
            .center_y()
            .radius(10.)
            .fill(t.surface)
            .border(1., t.border)
            .child(
                col()
                    .w(0.)
                    .grow(1.)
                    .px(10.)
                    .py(8.)
                    .gap(2.)
                    .child(label(&c.label, 11., 450., t.muted))
                    .child(
                        text(c.text.clone())
                            .font(TextStyle::new(13., 400.).lh(19.))
                            .color(t.ink)
                            .w_full()
                            .wrap_anywhere(),
                    )
                    .key(format!("diff-note-{i}"))
                    .label("Edit review comment")
                    .on_press(move |s: &mut State, tx: &mut Tx| s.edit_comment(i, tx)),
            )
            .child(
                t.icon(
                    &format!("diff-remove-{i}"),
                    "Remove comment",
                    &glyph::Cancel01,
                )
                .on_press(move |s: &mut State| s.remove_comment(i)),
            ),
    )
}
