use super::*;
use ghostty_vt::{
    render::{CellIterator, CursorViewport, Dirty, ImageLayer, RenderState, RowIterator},
    screen::CellWide,
    style::{RgbColor, Style, StyleColor, Underline},
};
pub const CW: f32 = 7.83;
pub const CH: f32 = 16.;
type Line = Arc<Vec<Run>>;
struct Run {
    start: u16,
    width: u16,
    text: String,
    style: Style,
    fg: Option<RgbColor>,
    bg: Option<RgbColor>,
}
#[derive(Default)]
pub struct Screen {
    images: Arc<[graphics::Placement]>,
    pub(super) pointer: pointer::Modes,
    pub(super) above: usize,
    below: usize,
    rows: Vec<Line>,
    selected: Vec<Option<(u16, u16)>>,
    cursor: Option<CursorViewport>,
}
pub struct Render {
    state: RenderState,
    rows: RowIterator,
    cells: CellIterator,
    lines: Vec<Line>,
}
impl Render {
    pub fn new() -> ghostty_vt::error::Result<Self> {
        Ok(Self {
            state: RenderState::new()?,
            rows: RowIterator::new()?,
            cells: CellIterator::new()?,
            lines: vec![],
        })
    }
    // Ghostty owns scrollback. Retain only visible lines, sharing unchanged
    // runs with the previous paint rather than reformatting the whole PTY.
    pub fn draw(
        &mut self,
        vt: &Terminal,
        history: usize,
        distance: usize,
        images: Option<&mut graphics::Images>,
    ) -> ghostty_vt::error::Result<Screen> {
        let snapshot = self.state.update(vt)?;
        let images = match images {
            Some(images) => images.visible(vt, &snapshot)?,
            None => Arc::default(),
        };
        let full =
            snapshot.dirty()? == Dirty::Full || self.lines.len() != snapshot.rows()? as usize;
        self.lines
            .resize_with(snapshot.rows()? as usize, Default::default);
        let mut rows = self.rows.update(&snapshot)?;
        let mut selected = Vec::with_capacity(self.lines.len());
        let mut y = 0;
        while let Some(row) = rows.next() {
            selected.push(row.selection()?.map(|range| (range.start_x, range.end_x)));
            let line = &mut self.lines[y];
            y += 1;
            if !full && !row.dirty()? {
                continue;
            }
            let placeholders = row.raw_row()?.has_kitty_virtual_placeholder()?;
            let mut cells = self.cells.update(row)?;
            let mut runs: Vec<Run> = Vec::new();
            let mut x = 0;
            while let Some(cell) = cells.next() {
                let start = x;
                x += 1;
                let raw = cell.raw_cell()?;
                let width = match raw.wide()? {
                    CellWide::Narrow => 1,
                    CellWide::Wide => 2,
                    _ => continue,
                };
                if !raw.has_text()? && !cell.has_styling()? {
                    continue;
                }
                let style = cell.style()?;
                let fg = cell.fg_color()?;
                let bg = cell.bg_color()?;
                if !runs.last().is_some_and(|r| {
                    r.start + r.width == start && r.style == style && r.fg == fg && r.bg == bg
                }) {
                    runs.push(Run {
                        start,
                        width: 0,
                        text: String::new(),
                        style,
                        fg,
                        bg,
                    })
                }
                let r = runs.last_mut().unwrap();
                r.width += width;
                if style.invisible
                    || !raw.has_text()?
                    || (placeholders && raw.codepoint()? == 0x10eeee)
                {
                    r.text.push(' ')
                } else {
                    cell.graphemes_utf8(&mut r.text)?
                }
            }
            *line = Arc::new(runs)
        }
        let cursor = if snapshot.cursor_visible()? {
            snapshot.cursor_viewport()?
        } else {
            None
        };
        snapshot.clean()?;
        let below = distance.min(history);
        Ok(Screen {
            images,
            pointer: pointer::Modes::read(vt)?,
            above: history - below,
            below,
            rows: self.lines.clone(),
            selected,
            cursor,
        })
    }
}
fn color(
    t: Theme,
    style: StyleColor,
    resolved: Option<RgbColor>,
    fallback: rune::Color,
) -> rune::Color {
    if let StyleColor::Palette(index) = style
        && index.0 < 16
    {
        return match index.0 {
            0 => t.under,
            1 | 9 => t.error,
            2 | 10 => t.success,
            3 | 11 => rune::Color::srgb(crate::settings::COLORS[3].1),
            4 | 12 => t.ink,
            5 | 13 => rune::Color::srgb(crate::settings::COLORS[5].1),
            6 | 14 => rune::Color::srgb(crate::settings::COLORS[1].1),
            7 => t.secondary,
            8 => t.muted,
            _ => t.ink,
        };
    }
    resolved.map_or(fallback, |c| {
        rune::Color::srgb(u32::from_be_bytes([0, c.r, c.g, c.b]))
    })
}
impl Screen {
    pub(super) fn history(&self) -> usize {
        self.above + self.below
    }
    pub(super) fn has_selection(&self) -> bool {
        self.selected.iter().any(Option::is_some)
    }
    pub fn view(&self, t: Theme) -> El {
        let mut stack = col().w_full().child(el().h(self.above as f32 * CH));
        let mut images = self.images.iter().peekable();
        while let Some(image) = images.next_if(|p| p.layer == ImageLayer::BelowBackground) {
            stack = stack.child(image.view(self.above))
        }
        // Only split out cell backgrounds if an image goes between them
        // and the glyphs. Plain terminal output stays a single pass.
        let separate = images
            .peek()
            .is_some_and(|p| p.layer == ImageLayer::BelowText);
        if separate {
            for (y, line) in self.rows.iter().enumerate() {
                for r in line.iter().filter(|r| r.bg.is_some() || r.style.inverse) {
                    let bg = if r.style.inverse {
                        color(t, r.style.fg_color, r.fg, t.ink)
                    } else {
                        color(t, r.style.bg_color, r.bg, t.surface)
                    };
                    stack = stack.child(
                        el().absolute(r.start as f32 * CW, (self.above + y) as f32 * CH)
                            .size(r.width as f32 * CW, CH)
                            .fill(bg),
                    )
                }
            }
            while let Some(image) = images.next_if(|p| p.layer == ImageLayer::BelowText) {
                stack = stack.child(image.view(self.above))
            }
        }
        for (y, line) in self.rows.iter().enumerate() {
            let mut strip = row().w_full().h(CH);
            for r in line.iter() {
                let mut fg = color(t, r.style.fg_color, r.fg, t.ink);
                let mut bg = color(t, r.style.bg_color, r.bg, t.surface);
                if r.style.inverse {
                    std::mem::swap(&mut fg, &mut bg)
                }
                if r.style.faint {
                    fg = fg.alpha(0.55)
                }
                let mut font = TextStyle::new(12.65, if r.style.bold { 700. } else { 400. })
                    .lh(CH)
                    .mono();
                if r.style.italic {
                    font = font.italic()
                }
                let mut cell = text(r.text.clone())
                    .font(font)
                    .color(fg)
                    .selectable(false)
                    .h(CH);
                if r.style.strikethrough {
                    cell = cell.strike(0, r.text.len(), Some(fg))
                }
                let w = CW * r.width as f32;
                let mut piece = col()
                    .absolute(r.start as f32 * CW, 0.)
                    .h(CH)
                    .w(w)
                    .child(cell);
                if !separate && (r.bg.is_some() || r.style.inverse) {
                    piece = piece.fill(bg)
                }
                if r.style.underline != Underline::None {
                    piece = piece.child(el().absolute(0., CH - 1.).w_full().h(1.).fill(fg))
                }
                strip = strip.child(piece)
            }
            if let Some((start, end)) = self.selected[y] {
                strip = strip.child(
                    el().key("terminal-selection")
                        .absolute(start as f32 * CW, 0.)
                        .size((end - start + 1) as f32 * CW, CH)
                        .fill(t.selected),
                )
            }
            if let Some(cursor) = self.cursor
                && cursor.y as usize == y
            {
                strip = strip.child(
                    el().absolute(cursor.x as f32 * CW, 0.)
                        .size(CW, CH)
                        .fill(t.ink.alpha(0.52)),
                )
            }
            stack = stack.child(strip)
        }
        for image in images {
            stack = stack.child(image.view(self.above))
        }
        stack.child(el().h(self.below as f32 * CH))
    }
}
