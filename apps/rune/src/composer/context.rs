use super::*;
use rune::{Align, LineCap, Path, Shape, Side, el};
use std::f32::consts::{FRAC_PI_2, TAU};

#[derive(Default)]
pub(crate) struct Indicator {
    hovered: bool,
    focused: bool,
}
impl Indicator {
    pub(super) fn open(&self) -> bool {
        self.hovered || self.focused
    }
}
impl Pane {
    fn trigger(self) -> &'static str {
        if self == Self::Main {
            "context"
        } else {
            "side-context"
        }
    }
    fn indicator(self, s: &mut State) -> &mut Indicator {
        match self {
            Self::Main => &mut s.chat.indicator,
            Self::Side => &mut s.children.chat.indicator,
        }
    }
}
pub(crate) fn dismiss(s: &mut State) -> bool {
    let mut dismissed = false;
    for pane in [Pane::Main, Pane::Side] {
        let v = pane.indicator(s);
        dismissed |= v.open();
        *v = Default::default()
    }
    dismissed
}
pub(crate) fn percent(ratio: f32) -> String {
    let n = (ratio * 1000.).round() as u64;
    if n.is_multiple_of(10) {
        format!("{}%", n / 10)
    } else {
        format!("{}.{}%", n / 10, n % 10)
    }
}
fn usage(s: &State, pane: Pane) -> Option<(u64, Option<u64>)> {
    let (n, m) = pane.chat(s).context.as_ref()?;
    let limit = m
        .as_ref()
        .or_else(|| pane.model(s))
        .and_then(|m| s.chat.catalog.capacity(m));
    Some((*n, limit))
}
fn summary(s: &State, pane: Pane) -> (Option<f32>, String) {
    let chat = pane.chat(s);
    let Some((tokens, max)) = usage(s, pane) else {
        return (
            None,
            if chat.failure.is_some() {
                "Could not load context usage."
            } else if chat.info.is_null() {
                "Loading context usage…"
            } else {
                "Usage appears after the first response."
            }
            .into(),
        );
    };
    let limit = max.map_or(String::new(), |n| format!(" / {}", grouped(n)));
    (
        max.map(|n| tokens as f32 / n as f32),
        format!("{}{limit} tokens", grouped(tokens)),
    )
}
pub(crate) fn details(s: &State) -> (Option<f32>, String) {
    summary(s, Pane::Main)
}
pub(super) fn button(s: &State, t: Theme, pane: Pane) -> El {
    let used = usage(s, pane).and_then(|(n, max)| max.map(|m| n as f32 / m as f32));
    let hint = used.map_or_else(
        || "Context usage unavailable".into(),
        |v| format!("{} context used", percent(v)),
    );
    let open = pane.chat(s).indicator.open();
    let arc = |fraction: f32| Path::arc([12., 12.], 9., -FRAC_PI_2, TAU * fraction - FRAC_PI_2);
    let mut ring =
        Shape::new()
            .view_box(24., 24.)
            .stroke_path(&arc(1.), 2.5, LineCap::Butt, t.border);
    if let Some(v) = used {
        let color = if v >= 0.9 {
            t.error
        } else if v >= 0.75 {
            t.warning
        } else {
            t.secondary
        };
        ring = ring.stroke_path(&arc(v.min(1.)), 2.5, LineCap::Butt, color)
    }
    let b = t
        .button(pane.trigger(), &hint)
        .expanded(open)
        .size(32., 32.)
        .px(0.)
        .center()
        .on_hover_change(move |s: &mut State, on, _| pane.indicator(s).hovered = on)
        .on_focus_within_change(move |s: &mut State, on, _| pane.indicator(s).focused = on)
        .on_press(move |s: &mut State| pane.indicator(s).focused = true)
        .child(el().size(20., 20.).shape(ring));
    if open { b.fill(t.hover) } else { b }
}
pub(super) fn popover(s: &State, t: Theme, pane: Pane) -> El {
    let (used, mut note) = summary(s, pane);
    let has_tokens = pane.chat(s).context.is_some();
    if has_tokens {
        note.push_str(" used")
    }
    let value = used.map_or("—".into(), |v| format!("{} used", percent(v)));
    let mut card = col()
        .key(if pane == Pane::Main {
            "context-popover"
        } else {
            "side-context-popover"
        })
        .role("tooltip")
        .w(280.)
        .padding(15.)
        .fill(t.elevated)
        .radius(12.)
        .border(1., t.border)
        .shadow(5., 18., t.shadow)
        .child(
            row()
                .w_full()
                .h(18.)
                .center_y()
                .child(label("Context window", 12., 400., t.ink))
                .child(spacer())
                .child(label(&value, 12., 400., t.ink)),
        )
        .child(
            col().py(12.).w_full().child(
                el().w_full()
                    .h(4.)
                    .role("progressbar")
                    .label("Context used")
                    .fill(t.elevated.mix(t.ink, 0.17))
                    .radius(2.)
                    .child(
                        el().w(250. * used.unwrap_or_default().min(1.))
                            .h(4.)
                            .radius(2.)
                            .fill(t.secondary),
                    ),
            ),
        )
        .child(label(&note, 12., 400., t.secondary).font(TextStyle::new(12., 400.).lh(18.)));
    if has_tokens {
        let detail = if used.is_some() {
            "Latest response"
        } else {
            "Latest response · Context limit unavailable"
        };
        card = card.child(
            label(detail, 12., 400., t.muted)
                .font(TextStyle::new(12., 400.).lh(18.))
                .pt(4.),
        )
    }
    card.inert()
        .anchored_fit(pane.trigger(), Side::Top, Align::End, 8.)
}
