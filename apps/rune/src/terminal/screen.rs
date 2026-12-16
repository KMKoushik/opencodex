use super::*;
use ghostty_vt::{
    render::{CellIterator, CursorViewport, Dirty, RenderState, RowIterator},
    screen::CellWide,
    style::{RgbColor, Style, Underline},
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
    pub(super) images: Vec<graphics::Placement>,
    pub(super) pointer: pointer::Modes,
    above: usize,
    below: usize,
    rows: Vec<Line>,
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
    ) -> ghostty_vt::error::Result<Screen> {
        let snapshot = self.state.update(vt)?;
        let full =
            snapshot.dirty()? == Dirty::Full || self.lines.len() != snapshot.rows()? as usize;
        self.lines
            .resize_with(snapshot.rows()? as usize, Default::default);
        let mut rows = self.rows.update(&snapshot)?;
        let mut y = 0;
        while let Some(row) = rows.next() {
            let line = &mut self.lines[y];
            y += 1;
            if !full && !row.dirty()? {
                continue;
            }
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
                if style.invisible || !raw.has_text()? {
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
            images: vec![],
            pointer: pointer::Modes::read(vt)?,
            above: history - below,
            below,
            rows: self.lines.clone(),
            cursor,
        })
    }
}
fn rgb(c: RgbColor) -> rune::Color {
    rune::Color::srgb(u32::from_be_bytes([0, c.r, c.g, c.b]))
}
impl Screen {
    pub fn view(&self, t: Theme) -> El {
        let mut stack = col().w_full().child(el().h(self.above as f32 * CH));
        for image in self.images.iter().take_while(|p| p.z < 0) {
            stack = stack.child(image.view(self.above))
        }
        for (y, line) in self.rows.iter().enumerate() {
            let mut strip = row().w_full().h(CH);
            for r in line.iter() {
                let mut fg = r.fg.map_or(t.ink, rgb);
                let mut bg = r.bg.map_or(t.surface, rgb);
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
                    .selectable(!self.pointer.tracking)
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
                if r.bg.is_some() || r.style.inverse {
                    piece = piece.fill(bg)
                }
                if r.style.underline != Underline::None {
                    piece = piece.child(el().absolute(0., CH - 1.).w_full().h(1.).fill(fg))
                }
                strip = strip.child(piece)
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
        for image in self.images.iter().skip_while(|p| p.z < 0) {
            stack = stack.child(image.view(self.above))
        }
        stack.child(el().h(self.below as f32 * CH))
    }
}
