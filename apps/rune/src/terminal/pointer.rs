use super::*;
use ghostty_vt::{
    error::Result,
    mouse::{self, Action, Button},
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
}
impl Session {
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
            session.send(Input::Key(key, key::Mods::empty()))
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
    if !mode.tracking {
        return view;
    }
    if mode.motion {
        view = view.on_pointer_move_local(|s: &mut State, p, tx| {
            if let Some(session) = &mut s.terminal.session
                && session.pointer.held.is_none()
                && !tx.mods().shift
            {
                session.report(Action::Motion, None, p.x, p.y, tx.mods())
            }
            tx.live_only()
        });
    }
    view.pointer_buttons([PointerButton::Middle, PointerButton::Secondary])
        .on_drag(|s: &mut State, d, tx| {
            let Some(session) = &mut s.terminal.session else {
                return;
            };
            let action = match d.phase {
                Phase::Down => {
                    tx.focus("terminal", false);
                    if tx.mods().shift {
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
            if let Some(button) = session.pointer.held {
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
