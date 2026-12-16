use super::*;
use ghostty_vt::{
    error::Result,
    mouse::{self, Action, Button},
    selection::{FormatOptions, SelectLineOptions, SelectWordOptions, Selection},
    terminal::{Point, PointCoordinate},
};
use rune::{Phase, PointerButton};

#[derive(Default, Clone, Copy, PartialEq)]
pub(super) struct Modes {
    pub tracking: bool,
    motion: bool,
    pixels: bool,
    alternate_scroll: bool,
}
impl Modes {
    pub fn read(vt: &Terminal) -> Result<Self> {
        let tracking = vt.is_mouse_tracking()?;
        Ok(Self {
            tracking,
            motion: tracking && vt.mode(Mode::ANY_MOUSE)?,
            pixels: tracking && vt.mode(Mode::SGR_PIXELS_MOUSE)?,
            alternate_scroll: !tracking
                && vt.active_screen()? == ghostty_vt::screen::Screen::Alternate
                && vt.mode(Mode::ALT_SCROLL)?,
        })
    }
}
pub(super) struct Report {
    action: Action,
    button: Option<Button>,
    mods: key::Mods,
    position: mouse::Position,
}
pub(super) struct Encoder {
    encoder: mouse::Encoder,
    event: mouse::Event,
}
impl Encoder {
    pub fn new() -> Result<Self> {
        let mut this = Self {
            encoder: mouse::Encoder::new()?,
            event: mouse::Event::new()?,
        };
        this.resize(80, 24);
        Ok(this)
    }
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.encoder.reset();
        let cell_width = CW.round() as u32;
        let cell_height = CH as u32;
        self.encoder.set_size(mouse::EncoderSize {
            screen_width: cols as u32 * cell_width,
            screen_height: rows as u32 * cell_height,
            cell_width,
            cell_height,
            padding_top: 0,
            padding_bottom: 0,
            padding_left: 0,
            padding_right: 0,
        });
    }
    pub fn encode(&mut self, vt: &Terminal, report: Report) -> Result<String> {
        self.event
            .set_action(report.action)
            .set_button(report.button)
            .set_mods(report.mods)
            .set_position(report.position);
        let pressed = report.action != Action::Release
            && matches!(
                report.button,
                Some(Button::Left | Button::Middle | Button::Right)
            );
        let mut buf = [0; 64];
        let n = self
            .encoder
            .set_options_from_terminal(vt)
            .set_any_button_pressed(pressed)
            .encode(&self.event, &mut buf)?;
        // The gateway accepts text. A legacy X10 report can contain non-UTF-8 bytes.
        Ok(std::str::from_utf8(&buf[..n])
            .unwrap_or_default()
            .to_owned())
    }
}
#[derive(Default)]
pub(super) struct Pointer {
    held: Option<Button>,
    last: Option<(u32, u32, key::Mods)>,
    wheel: f32,
    drag: Option<Drag>,
}
struct Drag {
    anchor: PointCoordinate,
    last: PointCoordinate,
    extend: bool,
    block: bool,
    edge: Option<(i32, Instant)>,
}
pub(super) enum Select {
    Clear,
    All,
    Word(PointCoordinate),
    Line(PointCoordinate),
    Range {
        anchor: PointCoordinate,
        end: PointCoordinate,
        extend: bool,
        block: bool,
    },
}
impl Select {
    // Resolve coordinates on the VT worker, never retaining an untracked
    // grid reference across a write, a scroll, or a resize.
    pub fn apply(self, vt: &Terminal) -> Result<()> {
        let at = |point| vt.grid_ref(Point::Screen(point));
        let selection = match self {
            Self::Clear => None,
            Self::All => vt.select_all()?,
            Self::Word(p) => vt.select_word(SelectWordOptions::new(at(p)?))?,
            Self::Line(p) => vt.select_line(SelectLineOptions::new(at(p)?))?,
            Self::Range {
                anchor,
                end,
                extend,
                block,
            } => {
                let existing = if extend { vt.selection()? } else { None };
                let start = match &existing {
                    Some(sel) => sel.start(),
                    None => at(anchor)?,
                };
                Some(Selection::new(start, at(end)?, block))
            }
        };
        vt.set_selection(selection.as_ref())?;
        Ok(())
    }
}
pub(super) fn copy(vt: &Terminal) -> Result<Option<String>> {
    use ghostty_vt::error::Error;
    let format = || FormatOptions::new().with_trim(true).with_unwrap(true);
    let mut bytes = vec![0; 4096];
    let n = match vt.format_selection_buf(format(), &mut bytes) {
        Err(Error::OutOfSpace { required }) if required <= 8 * 1024 * 1024 => {
            bytes.resize(required, 0);
            vt.format_selection_buf(format(), &mut bytes)?
        }
        result => result?,
    };
    Ok(n.filter(|n| *n != 0)
        .map(|n| String::from_utf8_lossy(&bytes[..n]).into_owned()))
}
impl Session {
    fn point(&self, x: f32, y: f32) -> PointCoordinate {
        let (cols, rows) = self.size;
        PointCoordinate {
            x: ((x / CW) as u16).min(cols.saturating_sub(1)),
            y: self.screen.above as u32 + ((y / CH) as u16).min(rows.saturating_sub(1)) as u32,
        }
    }
    fn select_drag(&mut self, d: &rune::Drag, tx: &mut Tx) {
        let end = self.point(d.x, d.y);
        if d.phase == Phase::Down {
            let extend = tx.mods().shift && d.clicks == 1 && self.screen.has_selection();
            let block = tx.mods().alt;
            self.pointer.drag = Some(Drag {
                anchor: end,
                last: end,
                extend,
                block,
                edge: None,
            });
            let op = match d.clicks {
                2 => Select::Word(end),
                3.. => Select::Line(end),
                _ if extend => Select::Range {
                    anchor: end,
                    end,
                    extend,
                    block,
                },
                _ => Select::Clear,
            };
            self.send(Input::Select(op));
            return;
        }
        let Some(drag) = &mut self.pointer.drag else {
            return;
        };
        if !d.cancelled() && d.dx.hypot(d.dy) > 3. {
            let dir = if d.y < 0. {
                -1
            } else if d.y >= d.h {
                1
            } else {
                0
            };
            if dir == 0 {
                drag.edge = None
            } else if drag.edge.is_none_or(|(prev, _)| prev != dir) {
                drag.edge = Some((dir, Instant::now()));
                tx.wake_after(Duration::ZERO)
            }
            if drag.last != end {
                drag.last = end;
                let op = Select::Range {
                    anchor: drag.anchor,
                    end,
                    extend: drag.extend,
                    block: drag.block,
                };
                self.send(Input::Select(op))
            }
        }
        if d.phase == Phase::Up {
            self.pointer.drag = None
        }
    }
    pub(super) fn edge_scroll(&mut self, tx: &mut Tx) {
        let Some(drag) = &mut self.pointer.drag else {
            return;
        };
        let Some((dir, due)) = drag.edge else { return };
        let now = Instant::now();
        if due > now {
            return;
        }
        let offset = self.screen.above;
        let next = offset
            .saturating_add_signed(dir as isize * 2)
            .min(self.screen.history());
        if next == offset {
            return;
        }
        let delay = Duration::from_millis(45);
        drag.edge = Some((dir, now + delay));
        tx.scroll_to_instant("terminal", 0., next as f32 * CH);
        tx.wake_after(delay);
        drag.last.y = next as u32
            + if dir > 0 {
                self.size.1.saturating_sub(1) as u32
            } else {
                0
            };
        let op = Select::Range {
            anchor: drag.anchor,
            end: drag.last,
            extend: drag.extend,
            block: drag.block,
        };
        self.send(Input::Select(op));
    }
    fn report(&mut self, action: Action, button: Option<Button>, x: f32, y: f32, m: rune::Mods) {
        let mut mods = key::Mods::empty();
        mods.set(key::Mods::SHIFT, m.shift);
        mods.set(key::Mods::ALT, m.alt);
        mods.set(key::Mods::CTRL, m.ctrl);
        mods.set(key::Mods::SUPER, m.cmd);
        // Rune's monospace advance is fractional; Ghostty's geometry is integer pixels.
        let x = x.max(0.) / CW * CW.round();
        let y = y.max(0.);
        if action == Action::Motion {
            let (cx, cy) = if self.screen.pointer.pixels {
                (x, y)
            } else {
                (x / CW.round(), y / CH)
            };
            let cell = Some((cx as u32, cy as u32, mods));
            if cell == self.pointer.last {
                return;
            }
            self.pointer.last = cell;
        } else {
            self.pointer.last = None
        }
        self.send(Input::Pointer(Report {
            action,
            button,
            mods,
            position: mouse::Position { x, y },
        }))
    }
}
fn wheel(s: &mut State, w: rune::WheelEvent, tx: &mut Tx) -> bool {
    let Some(session) = &mut s.terminal.session else {
        return false;
    };
    if w.mods.shift || w.cancelled {
        return false;
    }
    let mode = session.screen.pointer;
    if mode.tracking {
        let button = if w.dy.abs() >= 0.5 {
            if w.dy > 0. {
                Button::Four
            } else {
                Button::Five
            }
        } else if w.dx.abs() >= 0.5 {
            if w.dx > 0. {
                Button::Six
            } else {
                Button::Seven
            }
        } else {
            return true;
        };
        session.report(Action::Press, Some(button), w.x, w.y, w.mods)
    } else if mode.alternate_scroll {
        session.pointer.wheel += w.dy;
        let count = (session.pointer.wheel / CH).trunc() as i32;
        session.pointer.wheel %= CH;
        let key = if count > 0 {
            key::Key::ArrowUp
        } else {
            key::Key::ArrowDown
        };
        for _ in 0..count.unsigned_abs().min(12) {
            session.send(Input::Key(key, key::Mods::empty(), None))
        }
    } else {
        return false;
    }
    tx.live_only();
    true
}
pub(super) fn handlers(mut view: El, mode: Modes) -> El {
    if mode.tracking || mode.alternate_scroll {
        view = view.on_wheel(wheel)
    }
    if mode.motion {
        view = view.on_pointer_move_local(|s: &mut State, p, tx| {
            if let Some(session) = &mut s.terminal.session
                && session.pointer.held.is_none()
                && session.pointer.drag.is_none()
                && !tx.mods().shift
            {
                session.report(Action::Motion, None, p.x, p.y, tx.mods())
            }
            tx.live_only()
        });
    }
    if mode.tracking {
        view = view.pointer_buttons([PointerButton::Middle, PointerButton::Secondary])
    }
    view.on_drag(|s: &mut State, d, tx| {
        let Some(session) = &mut s.terminal.session else {
            return;
        };
        let action = match d.phase {
            Phase::Down => {
                tx.focus("terminal", false);
                if !session.screen.pointer.tracking || tx.mods().shift {
                    if tx.button() == PointerButton::Primary {
                        session.select_drag(d, tx)
                    }
                    return;
                }
                session.pointer.held = Some(match tx.button() {
                    PointerButton::Middle => Button::Middle,
                    PointerButton::Secondary => Button::Right,
                    _ => Button::Left,
                });
                Action::Press
            }
            Phase::Move => Action::Motion,
            Phase::Up => Action::Release,
        };
        if session.pointer.drag.is_some() {
            session.select_drag(d, tx)
        } else if let Some(button) = session.pointer.held {
            session.report(action, Some(button), d.x, d.y, tx.mods());
            if action == Action::Release {
                session.pointer.held = None
            }
        }
        if d.phase != Phase::Down {
            tx.live_only()
        }
    })
}
