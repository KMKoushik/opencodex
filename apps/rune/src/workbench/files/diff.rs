use super::*;
use crate::composer::review::Comment;
use rune_kit::{
    Kit,
    diff::{
        self as kit, DiffLook, DiffMode, DiffState, DiffView, FileDiff, FoldRow, LineKind,
        LineRange, LineRef, PreparedDiff, Side,
    },
};
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default)]
pub struct Review {
    state: DiffState,
    signature: u64,
    totals: (usize, usize),
    error: Option<String>,
}
pub struct Prepared {
    layout: PreparedDiff,
    signature: u64,
    totals: (usize, usize),
}

fn mode(split: bool) -> DiffMode {
    if split {
        DiffMode::Split
    } else {
        DiffMode::Unified
    }
}

// Expanding a gap is a second read. Never graft a newer set of changes
// onto the old hunk coordinates if the working tree changed between reads.
fn signature(file: &FileDiff) -> u64 {
    let mut hash = DefaultHasher::new();
    file.path().hash(&mut hash);
    for line in file
        .hunks
        .iter()
        .flat_map(|h| &h.lines)
        .filter(|l| l.kind != LineKind::Context)
    {
        (line.old, line.new, &line.text, line.no_newline).hash(&mut hash);
    }
    hash.finish()
}
fn parse(body: &Value) -> Result<FileDiff> {
    let source = body["patch"].as_str().ok_or("No text diff available.")?;
    if source.len() > 8 * 1024 * 1024 || source.lines().take(200_001).count() > 200_000 {
        return Err("This diff exceeds the preview limit.".into());
    }
    let mut files = kit::parse(source);
    if files.len() != 1 {
        return Err("Expected one file in the diff.".into());
    }
    Ok(files.remove(0))
}
pub fn prepare(body: Value, split: bool) -> Result<Box<Prepared>> {
    let file = parse(&body)?;
    Ok(Box::new(Prepared {
        signature: signature(&file),
        totals: (file.additions(), file.deletions()),
        layout: PreparedDiff::with_options(vec![file], mode(split), false, None),
    }))
}
impl Review {
    pub fn inline_editor(&self) -> bool {
        self.state.annotations().iter().any(|a| a.id == "pending")
    }
    pub fn loaded(&self) -> bool {
        !self.state.files().is_empty()
    }
    pub fn adopt(&mut self, p: Prepared, split: bool) {
        self.state = p.layout.into_state();
        self.state.set_mode(mode(split));
        self.totals = p.totals;
        self.signature = p.signature;
        self.error = None;
    }
}
impl State {
    pub fn clear_diff_selection(&mut self) {
        if self.panel.files.review.loaded() {
            self.panel.files.review.state.set_selection(None)
        }
    }
    pub fn has_inline_diff_editor(&self) -> bool {
        self.panel.files.review.inline_editor()
    }
    pub fn sync_diff_annotations(&mut self) {
        let f = &self.panel.files;
        if !f.review.loaded() {
            return;
        }
        let mut notes = crate::composer::review::diff_annotations(
            self,
            &f.directory,
            f.mode(),
            f.review.signature,
        );
        notes.retain(|n| {
            f.review
                .state
                .row_of_line(n.file, n.at.side, n.at.line)
                .is_some()
        });
        self.panel.files.review.state.set_annotations(notes);
    }
    fn fetch_context(&mut self, tail: bool) {
        let Some(Page::Document(path, true)) = self.panel.page.clone() else {
            return;
        };
        let f = &mut self.panel.files;
        let (dir, mode, expected) = (f.directory.clone(), f.mode(), f.review.signature);
        f.review.error = None;
        self.latest(
            |s| &s.panel_read,
            move |api| {
                let body = api.get(
                    "/workspace/diff",
                    &[
                        ("directory", &dir),
                        ("path", &path),
                        ("mode", mode),
                        ("full", "1"),
                    ],
                )?;
                let file = parse(&body)?;
                if signature(&file) != expected {
                    return Err(
                        "The changes on disk no longer match. Refresh the workspace.".into(),
                    );
                }
                let [hunk] = file.hunks.as_slice() else {
                    return Err("Whole-file context is unavailable.".into());
                };
                if hunk.first(Side::New) != 1 {
                    return Err("Missing the start of this file.".into());
                }
                let mut source = String::new();
                for line in hunk.lines.iter().filter(|l| l.new.is_some()) {
                    source.push_str(&line.text);
                    if !line.no_newline {
                        source.push('\n')
                    }
                }
                Ok(Arc::<str>::from(source))
            },
            move |s, res| {
                let review = &mut s.panel.files.review;
                match res {
                    Ok(text) => {
                        review.state.attach_file_text(0, text);
                        if tail {
                            let gap = review.state.files()[0].hunks.len();
                            review.state.expand(0, gap, kit::Expand::Down);
                        }
                        s.sync_diff_annotations();
                    }
                    Err(e) => {
                        review.state.fail_file_text(0);
                        review.error = Some(e)
                    }
                }
            },
        )
    }
    fn diff_comment(&mut self, range: Option<LineRange>, tx: &mut Tx) {
        if self.has_inline_diff_editor() {
            tx.focus("review-editor", false);
            return;
        }
        let Some(Page::Document(path, true)) = &self.panel.page else {
            return;
        };
        let f = &self.panel.files;
        let state = &f.review.state;
        let mut target = Comment::file(&f.directory, path, Some(f.mode()));
        if let Some(LineRange { start, end, .. }) = range.or_else(|| state.selection()) {
            let side = |at: LineRef| if at.side == Side::New { "new" } else { "old" };
            if start.side != end.side {
                target = target.quoted(format!(
                    "Diff selection: {} line {} to {} line {}.",
                    side(start),
                    start.line,
                    side(end),
                    end.line
                ));
            } else {
                let first = start.line.min(end.line);
                let last = start.line.max(end.line);
                let mut quote = String::new();
                let mut left = 8000;
                for n in (first..=last).take(8000) {
                    let Some(line) = state.line_text(0, LineRef::new(start.side, n)) else {
                        continue;
                    };
                    for c in line.chars().chain(std::iter::once('\n')) {
                        if left < c.len_utf16() {
                            left = 0;
                            break;
                        }
                        quote.push(c);
                        left -= c.len_utf16()
                    }
                    if left == 0 {
                        break;
                    }
                }
                target = Comment::file(
                    &f.directory,
                    path,
                    Some(&format!("{} · {}", f.mode(), side(start))),
                )
                .lines(first as usize, last as usize)
                .quoted(quote);
            }
            target = target.anchored(&f.directory, f.mode(), f.review.signature, end)
        }
        self.comment(target, tx)
    }
}
pub fn toolbar(s: &State, t: Theme, mut bar: El) -> El {
    let mut group = row().gap(2.).padding(2.).radius(7.).fill(t.under);
    for (n, title, icon) in [
        (0, "Unified", &glyph::LeftToRightListBullet),
        (1, "Split", &glyph::PanelRightOpen),
    ] {
        let mut b = t.icon(&format!("diff-{n}"), title, icon).size(26., 26.);
        if s.prefs.diff_split == (n == 1) {
            b = b.fill(t.glaze)
        }
        group = group.child(b.on_press(move |s: &mut State| {
            s.prefs.diff_split = n == 1;
            s.panel.files.review.state.set_mode(mode(n == 1));
        }))
    }
    bar = bar.child(group).child(
        t.icon("edit", "Edit file", &glyph::PencilEdit02)
            .on_press(State::edit_document),
    );
    bar.child(
        t.icon(
            "file-comment",
            "Comment on selection",
            &glyph::BubbleChatQuestion,
        )
        .on_press(|s: &mut State, tx: &mut Tx| s.diff_comment(None, tx)),
    )
}
pub fn view(s: &State, t: Theme) -> El {
    let review = &s.panel.files.review;
    let (plus, minus) = review.totals;
    let path = review.state.files()[0].path();
    let mut bar = row()
        .w_full()
        .h(40.)
        .center_y()
        .px(12.)
        .gap(6.)
        .fill(t.elevated)
        .child(symbol(&glyph::FileEdit, 15., t.warning))
        .child(label(path, 12.5, 500., t.ink).w(0.).grow(1.));
    if plus > 0 {
        bar = bar.child(label(&format!("+{plus}"), 12., 500., t.success))
    }
    if minus > 0 {
        bar = bar.child(label(&format!("−{minus}"), 12., 500., t.error))
    }
    let mut out = col().w_full().h(0.).grow(1.).child(bar);
    if let Some(e) = &review.error {
        out = out.child(label(e, 12., 400., t.error).w_full().wrap().padding(8.))
    }
    let k = Kit::neutral(t.dark);
    let look = DiffLook::from_kit(&k)
        .bg(t.surface)
        .text(t.ink)
        .muted(t.secondary)
        .faint(t.muted)
        .border(t.border)
        .header(t.elevated)
        .hover(t.hover)
        .separator(t.elevated)
        .empty(t.under)
        .added_bar(t.success)
        .removed_bar(t.error)
        .accent(t.accent, t.ink);
    let file = &review.state.files()[0];
    let tail = !review.state.can_expand(0)
        && file.sole_side().is_none()
        && file.hunks.last().is_some_and(|h| {
            h.lines
                .iter()
                .rev()
                .take_while(|l| l.kind == LineKind::Context)
                .take(3)
                .count()
                == 3
        });
    let diff = DiffView::new(
        |s: &State| &s.panel.files.review.state,
        |s: &mut State| &mut s.panel.files.review.state,
    )
    .key("workspace-diff")
    .look(look)
    .code_font(TextStyle::new(12.5, 400.).mono().lh(20.))
    .fold_row(FoldRow::LineInfo)
    .header_height(0.)
    .sticky_headers(false)
    .scroll_bar(true)
    .focusable(true)
    .on_fetch_text(|s: &mut State, _, _| s.fetch_context(false))
    .decorate_row(move |s, meta, line| {
        if !tail || meta.index + 1 != s.panel.files.review.state.row_count() {
            return line;
        }
        col()
            .w_full()
            .child(line)
            .child(DiffView::<State>::sticky_annotation(
                &s.panel.files.review.state,
                t.button("diff-trailing", "Show more lines below")
                    .w_full()
                    .h(30.)
                    .fill(t.elevated)
                    .child(symbol(&glyph::ArrowDown01, 14., t.muted))
                    .child(
                        label(
                            "More unchanged context may be available",
                            11.5,
                            400.,
                            t.muted,
                        )
                        .shrink(),
                    )
                    .on_press(|s: &mut State| s.fetch_context(true)),
            ))
    })
    .annotation(move |s, n| {
        DiffView::<State>::sticky_annotation(
            &s.panel.files.review.state,
            crate::composer::review::diff_annotation(s, t, &n.id),
        )
    })
    .on_comment(|s: &mut State, range, tx| s.diff_comment(Some(range), tx))
    .build(s, &k);
    out.child(diff)
}
