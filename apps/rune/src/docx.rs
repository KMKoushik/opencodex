//! Read-only Word previews shared by workspace files and chat attachments.
use crate::{State, theme::*};
use rune::{
    El, Key, KeyEvent, Pixels, ScrollSpec, Span, SurfaceFit, TextEdit, TextHighlight, TextStyle,
    Tx, col, el, row, text, text_input,
};
use std::ops::Range;
mod parse;

#[derive(Default, PartialEq)]
struct Style {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    small: bool,
}
#[derive(Default)]
struct Paragraph {
    text: String,
    heading: u8,
    list: bool,
    indent: f32,
    styles: Vec<(Range<usize>, Style)>,
    images: Vec<Pixels>,
}
enum Block {
    Text(Paragraph),
    Row(Vec<Cell>),
}
struct Cell {
    span: u8,
    blocks: Vec<Block>,
}
impl Block {
    fn visit(&self, scan: &mut impl FnMut(&Paragraph)) {
        match self {
            Self::Text(p) => scan(p),
            Self::Row(cells) => {
                for cell in cells {
                    for block in &cell.blocks {
                        block.visit(scan)
                    }
                }
            }
        }
    }
    fn render(
        &self,
        t: Theme,
        width: f32,
        nested: bool,
        paragraph: &mut impl FnMut(&Paragraph, f32, bool) -> El,
    ) -> El {
        let cells = match self {
            Self::Text(p) => return paragraph(p, width, nested),
            Self::Row(cells) => cells,
        };
        let columns = cells.iter().map(|c| c.span as usize).sum::<usize>() as f32;
        let mut line = row().w_full();
        for cell in cells {
            let weight = f32::from(cell.span);
            let w = width * weight / columns;
            let pad = (w * 0.1).clamp(0., 8.);
            let mut column = col()
                .w(0.)
                .grow(weight)
                .padding(pad)
                .border(1., t.border)
                .gap(8.);
            for block in &cell.blocks {
                column = column.child(block.render(t, w - 2. * pad, true, paragraph))
            }
            line = line.child(column)
        }
        line
    }
}
struct Hit {
    block: usize,
    paragraph: usize,
    range: Range<usize>,
}
#[derive(Default)]
struct Find {
    query: TextEdit,
    hits: Vec<Hit>,
    index: usize,
    modal: bool,
}
fn page_key(modal: bool) -> &'static str {
    if modal {
        "attachment-page"
    } else {
        "word-page"
    }
}
fn query_key(modal: bool) -> &'static str {
    if modal {
        "attachment-query"
    } else {
        "word-query"
    }
}
pub struct Word {
    blocks: Vec<Block>,
    find: Option<Find>,
    revision: u64,
}
pub fn supported(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("docx"))
}
fn toolbar(t: Theme) -> El {
    col()
        .w_full()
        .fill(t.surface)
        .child(row().h(31.).w_full().center_y().px(16.).child(label(
            "Word document · Read-only preview",
            12.,
            400.,
            t.secondary,
        )))
        .child(el().w_full().h(1.).fill(t.border))
}
pub fn pending(t: Theme, body: El) -> El {
    col().w_full().child(toolbar(t)).child(body)
}
impl Word {
    pub fn read(bytes: &[u8]) -> crate::Result<Box<Self>> {
        let blocks = parse::parse(bytes)?;
        Ok(Box::new(Self {
            blocks,
            find: None,
            revision: 0,
        }))
    }
    fn search(&mut self, tx: &mut Tx) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        find.index = 0;
        find.hits.clear();
        self.revision += 1;
        if find.query.text.is_empty() || find.query.text.len() > 128 * 1024 {
            return;
        }
        let Ok(pattern) = regex::RegexBuilder::new(&regex::escape(&find.query.text))
            .case_insensitive(true)
            .size_limit(1024 * 1024)
            .build()
        else {
            return;
        };
        for (block, item) in self.blocks.iter().enumerate() {
            let mut paragraph = 0;
            item.visit(&mut |p| {
                find.hits
                    .extend(
                        pattern
                            .find_iter(&p.text)
                            .take(2001 - find.hits.len())
                            .map(|m| Hit {
                                block,
                                paragraph,
                                range: m.range(),
                            }),
                    );
                paragraph += 1;
            });
            if find.hits.len() > 2000 {
                break;
            }
        }
        self.step(0, tx)
    }
    fn step(&mut self, delta: isize, tx: &mut Tx) {
        let Some(f) = &mut self.find else { return };
        let count = f.hits.len().min(2000);
        if count == 0 {
            return;
        }
        f.index = (f.index as isize + delta).rem_euclid(count as isize) as usize;
        self.revision += 1;
        tx.scroll_center_highlight_in_instant(
            page_key(f.modal),
            format!("word-block-{}", f.hits[f.index].block),
            "word-hit",
        )
    }
    fn render(&self, t: Theme, index: usize, width: f32, pad: f32) -> El {
        let Some(block) = self.blocks.get(index) else {
            return col();
        };
        let mut number = 0;
        let mut paragraph = |p: &Paragraph, width: f32, table: bool| {
            let size = match p.heading {
                1 => 24.,
                2 => 20.25,
                3 => 17.25,
                _ => 15.,
            };
            let font = if p.heading > 0 {
                TextStyle::new(size, 600.).lh(size * 1.3)
            } else {
                TextStyle::new(size, 400.).lh(24.75)
            };
            let mut out = col().w_full().pl(if p.list {
                (p.indent + 6.).min(width * 0.3)
            } else {
                0.
            });
            if !table {
                if p.heading > 0 {
                    out = out
                        .pt(if index == 0 { 0. } else { size * 1.25 })
                        .pb(size * 0.5)
                } else if !p.list
                    || !matches!(self.blocks.get(index+1),Some(Block::Text(n)) if n.list)
                {
                    out = out.pb(15.)
                }
            }
            if !p.text.is_empty() {
                let spans = p
                    .styles
                    .iter()
                    .map(|(r, style)| {
                        let mut span = Span::new(r.start, r.end);
                        if style.bold {
                            span = span.bold()
                        }
                        if style.italic {
                            span = span.italic()
                        }
                        if style.underline {
                            span = span.underline(t.ink)
                        }
                        if style.small {
                            span = span.size(size * 0.8)
                        }
                        span
                    })
                    .collect::<Vec<_>>();
                let mut body = text(p.text.clone())
                    .font(font)
                    .color(t.ink)
                    .w_full()
                    .wrap_anywhere()
                    .selectable(true)
                    .strikes(
                        p.styles
                            .iter()
                            .filter(|(_, s)| s.strike)
                            .map(|(r, _)| (r.start, r.end, Some(t.ink))),
                    )
                    .spans(spans);
                if let Some(find) = &self.find {
                    let first = find
                        .hits
                        .partition_point(|h| (h.block, h.paragraph) < (index, number));
                    body = body.text_highlights(
                        find.hits
                            .iter()
                            .enumerate()
                            .skip(first)
                            .take_while(|(_, h)| (h.block, h.paragraph) == (index, number))
                            .map(|(i, h)| {
                                let hit = TextHighlight::new(
                                    h.range.clone(),
                                    t.warning.alpha(if i == find.index { 0.45 } else { 0.15 }),
                                );
                                if i == find.index {
                                    hit.key("word-hit")
                                } else {
                                    hit
                                }
                            }),
                    )
                }
                out = out.child(body)
            }
            number += 1;
            for image in &p.images {
                let (w, h) = image.size();
                let shown = (w as f32).min(width.max(1.));
                out = out.child(
                    el().size(shown, shown * h as f32 / w.max(1) as f32)
                        .pixels_fit(image, SurfaceFit::Fit),
                )
            }
            out
        };
        let inner = width - pad * 2.;
        let mut content = block.render(t, inner, false, &mut paragraph);
        if matches!(block, Block::Row(_))
            && !matches!(self.blocks.get(index + 1), Some(Block::Row(_)))
        {
            content = content.pb(15.)
        }
        col()
            .w_full()
            .fill(t.surface)
            .px(pad)
            .pt(if index == 0 { pad } else { 0. })
            .pb(if index + 1 == self.blocks.len() {
                pad
            } else {
                0.
            })
            .child(content)
    }
    pub fn view(&self, t: Theme, name: &str, width: f32, modal: bool) -> El {
        let margin = (width * 0.12).clamp(12., 32.);
        let page = (width - 2. * margin).clamp(60., 800.);
        let pad = (page * 0.18).clamp(16., 64.);
        let root = col()
            .w_full()
            .h(0.)
            .grow(1.)
            .fill(t.under)
            .child(toolbar(t));
        let mut root = root.child(
            col()
                .key(page_key(modal))
                .role("region")
                .label(name.to_owned())
                .focusable(true)
                .w_full()
                .h(0.)
                .grow(1.)
                .items_center()
                .py(margin)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col()
                        .w(page)
                        .growth(Default::default())
                        .virtual_rows(
                            self.blocks.len(),
                            40.,
                            |_: &State, i| format!("word-block-{i}").into(),
                            move |s: &State, i| {
                                s.word(modal)
                                    .map_or_else(col, |doc| doc.render(t, i, page, pad))
                            },
                        )
                        .virtual_rows_version((self.revision, page.to_bits(), t.dark)),
                ),
        );
        if let Some(f) = &self.find {
            let n = f.hits.len();
            let count = if n == 0 {
                "0/0".into()
            } else {
                format!(
                    "{}/{}{}",
                    f.index + 1,
                    n.min(2000),
                    if n > 2000 { "+" } else { "" }
                )
            };
            let bar_width = (width - 2. * margin - 20.).clamp(160., 340.);
            let mut bar = row()
                .key("word-search")
                .role("search")
                .label("Find in document")
                .absolute((width - margin - 10. - bar_width).max(0.), 42. + margin)
                .w(bar_width)
                .h(38.)
                .radius(10.)
                .shadow(5., 16., t.shadow)
                .border(1., t.border)
                .px(8.)
                .gap(4.)
                .center_y()
                .fill(t.elevated)
                .child(
                    text_input(&f.query, TextStyle::new(13., 400.))
                        .key(query_key(modal))
                        .px(8.)
                        .h(28.)
                        .radius(6.)
                        .border(1., t.border)
                        .label("Find in document")
                        .placeholder("Find in document", t.muted)
                        .color(t.ink)
                        .w(0.)
                        .grow(1.)
                        .on_edit(move |s: &mut State| {
                            &mut s.word_mut(modal).unwrap().find.as_mut().unwrap().query
                        })
                        .on_input_change(move |s: &mut State, tx| {
                            if let Some(doc) = s.word_mut(modal) {
                                doc.search(tx)
                            }
                        })
                        .on_key_preview(State::word_key),
                )
                .child(label(&count, 12., 400., t.secondary));
            for (key, title, icon, delta) in [
                ("word-prev", "Previous match", &glyph::ArrowUp02, -1),
                ("word-next", "Next match", &glyph::ArrowDown01, 1),
                ("word-close", "Close find", &glyph::Cancel01, 0),
            ] {
                bar = bar.child(t.icon(key, title, icon).size(24., 25.).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        if let Some(doc) = s.word_mut(modal) {
                            if delta == 0 {
                                doc.close(tx)
                            } else {
                                doc.step(delta, tx)
                            }
                        }
                    },
                ))
            }
            root = root.child(bar)
        }
        root
    }
    fn close(&mut self, tx: &mut Tx) {
        let Some(f) = self.find.take() else { return };
        self.revision += 1;
        tx.focus(page_key(f.modal), false)
    }
}
impl State {
    fn word(&self, modal: bool) -> Option<&Word> {
        if modal {
            self.attachment_word()
        } else {
            self.workspace_word()
        }
    }
    fn word_mut(&mut self, modal: bool) -> Option<&mut Word> {
        if modal {
            self.attachment_word_mut()
        } else {
            self.workspace_word_mut()
        }
    }
    pub fn word_key(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        let modal = self.preview_open();
        if !modal
            && (tx.focus_within("composer")
                || self.settings.active()
                || self.board.title.is_some()
                || tx.focused() == Some("review-editor"))
        {
            return false;
        }
        let Some(doc) = self.word_mut(modal) else {
            return false;
        };
        match e.key {
            Key::Command('f') => {
                doc.find.get_or_insert_with(|| Find {
                    modal,
                    ..Default::default()
                });
                tx.focus_when_shown(query_key(modal), true)
            }
            Key::Escape if doc.find.is_some() => doc.close(tx),
            Key::Enter if tx.focused() == Some(query_key(modal)) => {
                doc.step(if e.mods.shift { -1 } else { 1 }, tx)
            }
            Key::Command('g') | Key::Function(3) if doc.find.is_some() => {
                doc.step(if e.mods.shift { -1 } else { 1 }, tx)
            }
            _ => return false,
        }
        true
    }
}
