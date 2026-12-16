use rune::{Color, El, TextStyle, el, row, text};
#[allow(non_upper_case_globals, dead_code)]
pub mod glyph {
    include!(concat!(env!("OUT_DIR"), "/icons.rs"));
}
pub fn symbol(svg: &'static rune::Icon, size: f32, color: Color) -> El {
    rune::icon(svg, size).color(color)
}

/// Default light/dark output of apps/web/src/features/theme/theme.ts deriveTokens.
#[derive(Clone, Copy)]
pub struct Theme {
    pub user: Color,
    pub elevated: Color,
    pub surface: Color,
    pub under: Color,
    pub ink: Color,
    pub secondary: Color,
    pub muted: Color,
    pub border: Color,
    pub selected: Color,
    pub hover: Color,
    pub success: Color,
    pub error: Color,
    pub accent: Color,
    pub glaze: Color,
    pub shadow: Color,
}

impl Theme {
    pub fn new(dark: bool) -> Self {
        let pair = |light, night| Color::srgb(if dark { night } else { light });
        let ink = pair(0x18181a, 0xededf0);
        Self {
            user: pair(0xdededd, 0x303033),
            elevated: pair(0xfafaf9, 0x242427),
            surface: pair(0xf9f9f8, 0x1a1a1d),
            under: pair(0xf1f1ef, 0x141416),
            ink,
            secondary: pair(0x48484a, 0xb0b0b3),
            muted: pair(0x666667, 0x828285),
            border: ink.alpha(if dark { 0.156 } else { 0.117 }),
            selected: ink.alpha(if dark { 0.1 } else { 0.083 }),
            hover: ink.alpha(if dark { 0.068 } else { 0.053 }),
            success: pair(0x1e7a3a, 0x5fd47f),
            error: pair(0xc0392b, 0xff7b72),
            accent: pair(0x2464c0, 0x356fcd),
            glaze: pair(0xffffff, 0x29292c),
            shadow: Color::srgb(0).alpha(if dark { 0.28 } else { 0.085 }),
        }
    }
    pub fn button(self, key: &str, label: &str) -> El {
        row()
            .key(key.to_owned())
            .role("button")
            .label(label.to_owned())
            .focusable(true)
            .h(30.)
            .center_y()
            .gap(8.)
            .px(9.)
            .radius(7.)
            .hover_fill(self.hover)
    }
    pub fn icon(self, key: &str, title: &str, svg: &'static rune::Icon) -> El {
        self.button(key, title)
            .help(title.to_owned())
            .px(0.)
            .size(28., 28.)
            .center()
            .child(symbol(svg, 16., self.secondary))
    }
    pub fn ceramic(self, base: El) -> El {
        base.gradient(self.glaze, self.elevated)
            .border_gradient(1., self.border, self.hover)
            .shadow(2., 5., self.shadow)
    }
}

pub fn label(value: &str, size: f32, weight: f32, color: Color) -> El {
    text(value.to_owned())
        .font(TextStyle::new(size, weight))
        .color(color)
        .truncate()
        .shrink()
        .min_w(0.)
}
pub fn spacer() -> El {
    el().grow(1.)
}
