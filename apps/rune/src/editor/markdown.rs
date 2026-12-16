use super::*;
use rune::{ScrollSpec, TextSelection};
use rune_kit::{
    Markdown,
    markdown::{Block, Highlight, Rendered, parse_cached},
};

// Rune virtualizes top-level blocks, but reports a separate searchable text
// for each list paragraph and table cell. Index those once per source revision.
pub(super) struct Index {
    pub(super) rendered: Rendered,
    roots: Vec<usize>,
    starts: Vec<usize>,
}
fn leaves(block: &Block) -> usize {
    match block {
        Block::Para(v) | Block::Heading(_, v) => usize::from(!v.text.is_empty()),
        Block::Code(v) | Block::Diff(v) | Block::Mermaid(v) => usize::from(!v.is_empty()),
        Block::Image { alt, .. } => usize::from(!alt.is_empty()),
        Block::Rule => 0,
        Block::Quote(items) => items.iter().map(leaves).sum(),
        Block::List { items, .. } => items.iter().flatten().map(leaves).sum(),
        Block::Table(t) => t
            .head
            .iter()
            .chain(t.rows.iter().flatten())
            .filter(|v| !v.text.is_empty())
            .count(),
    }
}
impl Draft {
    fn nested(&self) -> Option<&crate::chat::images::Nested> {
        self.nested
            .get_or_init(|| crate::chat::images::Layout::scan(&self.text.text).nested)
            .as_ref()
    }
    pub(super) fn index(&self) -> &Index {
        self.rendered.get_or_init(|| {
            let src = &self.text.text;
            let (rendered, blocks) = if let Some(nested) = self.nested() {
                let transform = nested.transform();
                let dialect = rune_kit::markdown::Dialect::new();
                (
                    Rendered::new_with_transform(src, dialect, &transform),
                    rune_kit::markdown::parse_cached_with_transform(src, dialect, &transform),
                )
            } else {
                (Rendered::new(src), parse_cached(src))
            };
            let roots = blocks
                .iter()
                .enumerate()
                .flat_map(|(i, b)| std::iter::repeat_n(i, leaves(b)))
                .collect();
            let starts = rendered
                .texts()
                .enumerate()
                .map(|(i, t)| {
                    rendered
                        .source_ranges(src, i, 0..t.chars().next().map_or(0, char::len_utf8))
                        .first()
                        .map_or(0, |r| r.start)
                })
                .collect();
            Index {
                rendered,
                roots,
                starts,
            }
        })
    }
}
impl Index {
    pub(super) fn reveal(&self, byte: usize, tx: &mut Tx) {
        let i = self
            .starts
            .partition_point(|&start| start <= byte)
            .saturating_sub(1);
        if let Some(root) = self.roots.get(i) {
            tx.scroll_center_highlight_in_instant(
                "file-markdown",
                format!("b{root}"),
                "file-active-hit",
            )
        } else {
            tx.scroll_center_in_instant("file-markdown", "file-active-hit")
        }
    }
}
impl Edits {
    pub fn markdown_anchor(&self, id: &str, tx: &mut Tx) {
        let Some(src) = self.markdown() else { return };
        let Some(id) = form_urlencoded::parse(format!("id={id}").as_bytes())
            .next()
            .map(|(_, v)| v.into_owned())
        else {
            return;
        };
        let mut counts = HashMap::new();
        for (i, block) in parse_cached(src).iter().enumerate() {
            let Block::Heading(_, heading) = block else {
                continue;
            };
            let slug = heading
                .text
                .to_lowercase()
                .chars()
                .filter_map(|c| {
                    if c.is_whitespace() {
                        Some('-')
                    } else {
                        (c.is_alphanumeric() || matches!(c, '-' | '_')).then_some(c)
                    }
                })
                .collect::<String>();
            let count = counts.entry(slug.clone()).or_insert(0usize);
            let key = if *count == 0 {
                slug
            } else {
                format!("{slug}-{count}")
            };
            *count += 1;
            if key == id {
                tx.scroll_center_in_instant("file-markdown", format!("b{i}"));
                break;
            }
        }
    }
    // Selection offsets refer to rendered text. Only attach a file location
    // when the parser can map both endpoints back to the current source.
    fn markdown_selection(&self, selection: &TextSelection) -> Option<Comment> {
        let (dir, path) = self.visible.as_ref()?;
        let d = &self.drafts[self.visible.as_ref()?];
        let src = self.markdown()?;
        let quote = selection.text();
        if selection.truncated() || quote.trim().is_empty() || quote.encode_utf16().count() > 8000 {
            return None;
        }
        let map = d.index();
        let rendered = &map.rendered;
        let endpoint = |item: &rune::SelectedText, end: bool| {
            let range = item.range();
            let block = item
                .path()
                .split('/')
                .find_map(|p| p.strip_prefix('b')?.parse::<usize>().ok());
            let mut candidates = rendered.texts().enumerate().filter(|(i, text)| {
                map.roots.get(*i).copied() == block
                    && text.len() == item.len()
                    && text.get(range.clone()) == Some(item.text())
            });
            let index = candidates.next()?.0;
            if candidates.next().is_some() {
                return None;
            }
            let ranges = rendered.source_ranges(src, index, range);
            let byte = if end {
                ranges.last()?.end.saturating_sub(1)
            } else {
                ranges.first()?.start
            };
            Some(d.starts().partition_point(|&i| i <= byte) - 1)
        };
        let mut selected = selection.texts().iter().filter(|t| t.is_selected());
        let from = selected.next()?;
        let first = endpoint(from, false)?;
        let last = endpoint(selected.next_back().unwrap_or(from), true)?;
        Some(
            Comment::file(dir, path, None)
                .source_lines(dir, path, &d.version, first, last)
                .preview_quote(d.quote(first, last)?, quote),
        )
    }
}
pub fn markdown_view(
    s: &State,
    t: Theme,
    width: f32,
    src: &str,
    revision: u64,
    link: fn(&mut State, &str, &mut Tx),
) -> El {
    let pad = (width * 0.075).clamp(20., 48.);
    let find = s.edits.find.as_ref();
    let mut md = Markdown::new(src.to_owned())
        .key(format!("preview-{revision}"))
        .on_link_tx(link)
        .selectable(true)
        .tasks_read_only()
        .scroll_wide(true)
        .wrap_anywhere(true)
        .windowed(true);
    if src.contains("![")
        && let Some(key @ (dir, path)) = &s.edits.visible
        && let Some(base) = std::path::Path::new(dir).join(path).parent()
    {
        md = crate::chat::images::attach(
            s,
            md,
            &s.drafts.key,
            base,
            crate::chat::images::Context::Document(s.edits.drafts[key].nested()),
            width.min(820.) - 2. * pad,
            t,
        );
    } else if src.contains("opencodex://session/") || src.contains("canvas:") {
        md = crate::chat::cards::attach(s, md, width, t, false, None);
    }
    if let Some(f) = find {
        md = md.highlights(f.rendered.iter().take(2000).enumerate().map(|(i, rs)| {
            let mark = if i == f.index {
                Highlight::new().current_match(true).key("file-active-hit")
            } else {
                Highlight::new()
            };
            (rs.clone(), mark)
        }))
    }
    let prose = md.render(
        &crate::theme::markdown(
            t,
            width.min(820.) - 2. * pad,
            TextStyle::new(14., 400.).lh(24.5),
        )
        .text(t.secondary)
        .image_margin(20., 20.)
        .heading_color(t.ink)
        .strong_color(t.ink)
        .table_cell_padding(14., 9.)
        .code_block_font(TextStyle::new(12.6, 400.).mono().lh(22.4))
        .heading_font(1, TextStyle::new(26., 600.).lh(34.))
        .heading_font(2, TextStyle::new(20., 600.).lh(28.))
        .heading_font(3, TextStyle::new(16., 600.).lh(22.))
        .heading_margin(1, 0., 24.)
        .heading_margin(2, 32., 24.)
        .heading_margin(3, 24., 16.),
    );
    let mut out = col().w_full().h(0.).grow(1.).child(
        col()
            .key("file-markdown")
            .focusable(true)
            .w_full()
            .h_full()
            .items_center()
            .pt(32.)
            .pb(64.)
            .px(pad)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .selection_group(true)
            .on_selection_change(|s: &mut State, change, _| {
                if !change.dragging()
                    && let Some(sel) = change.selection()
                    && let Some(target) = s.edits.markdown_selection(sel)
                {
                    s.preview_selection(target)
                }
            })
            .child(prose.w_full().max_w(820. - 2. * pad)),
    );
    if let Some(f) = find {
        out = out.child(
            col()
                .absolute(0., 10.)
                .w_full()
                .px(12.)
                .items_end()
                .child(find_bar(t, f, true)),
        )
    }
    out
}
