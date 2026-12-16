use rune::{Color, El, TextStyle, el, row, text};
#[allow(non_upper_case_globals, dead_code, clippy::type_complexity)]
pub mod glyph {
    include!(concat!(env!("OUT_DIR"), "/icons.rs"));
}
pub fn symbol(svg: &'static rune::Icon, size: f32, color: Color) -> El {
    rune::icon(svg, size).color(color)
}
pub fn preview_error(
    t: Theme,
    message: &str,
    retry: impl Fn(&mut crate::State, &mut rune::Tx) + 'static,
) -> El {
    rune::col()
        .w_full()
        .role("alert")
        .gap(8.)
        .padding(16.)
        .child(label(message, 13., 400., t.error).w_full().wrap_anywhere())
        .child(
            t.button("preview-retry", "Retry")
                .w(54.)
                .fill(t.selected)
                .child(label("Retry", 13., 500., t.ink))
                .on_press(retry),
        )
}

/// Default light/dark output of apps/web/src/features/theme/theme.ts deriveTokens.
#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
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
    pub warning: Color,
    pub accent: Color,
    pub project_blue: Color,
    pub glaze: Color,
    pub shadow: Color,
}

impl Theme {
    pub fn resolve(dark: bool, prefs: &crate::composer::Preferences) -> Self {
        let i = dark as usize;
        let mut theme = Self::preset(dark, prefs.themes[i]);
        let [accent, surface, ink] = prefs.colors[i];
        if prefs.colors[i] == [None; 3] && prefs.contrast[i].is_none() {
            return theme;
        }
        let presets = Self::presets(dark);
        let (_, base) = presets.get(prefs.themes[i]).unwrap_or(&presets[0]);
        let rgb = |v: u32| {
            [
                (v >> 16 & 255) as f32,
                (v >> 8 & 255) as f32,
                (v & 255) as f32,
            ]
        };
        let color =
            |[r, g, b]: [f32; 3]| Color::srgb((r as u32) << 16 | (g as u32) << 8 | b as u32);
        let mix = |a: [f32; 3], b: [f32; 3], k: f32| {
            std::array::from_fn(|j| (a[j] + (b[j] - a[j]) * k.clamp(0., 1.)).round())
        };
        let bg = rgb(surface.unwrap_or(base[0]));
        let fg = rgb(ink.unwrap_or(base[1]));
        let ac = rgb(accent.unwrap_or(base[8]));
        let standard = if dark { 60 } else { 45 };
        let contrast = prefs.contrast[i].unwrap_or(standard).min(100);
        let offset = contrast as f32 - standard as f32;
        let c = standard as f32 / 100.
            + offset * (0.01 + 0.7 / 60.) * if offset > 0. { 2. } else { 1. };
        let under = if surface.is_none() {
            rgb(base[2])
        } else if dark {
            mix(bg, [0.; 3], 0.16 + offset * 0.0015)
        } else {
            mix(bg, fg, 0.04 + offset * 0.0012)
        };
        let luminance = |v: [f32; 3]| {
            let [r, g, b] = v.map(|n| {
                let x = n / 255.;
                if x <= 0.04045 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let backgrounds = [luminance(bg), luminance(under)];
        let readable = |seed| {
            for step in 0..10 {
                let candidate = mix(seed, fg, step as f32 / 10.);
                let l = luminance(candidate);
                if backgrounds.iter().all(|&b| l.max(b) / l.min(b) >= 4.5) {
                    return color(candidate);
                }
            }
            color(fg)
        };
        theme.surface = color(bg);
        theme.under = color(under);
        theme.ink = color(fg);
        theme.accent = color(ac);
        theme.secondary = readable(mix(bg, fg, if dark { 0.65 } else { 0.74 } + c * 0.1));
        theme.muted = readable(mix(bg, fg, if dark { 0.42 } else { 0.45 } + c * 0.12));
        theme.elevated = color(if dark {
            mix(bg, fg, 0.03 + c * 0.03)
        } else {
            mix(bg, [255.; 3], 0.16 + c * 0.12)
        });
        theme.glaze = color(if dark {
            mix(bg, fg, 0.07 + c * 0.05)
        } else {
            mix(bg, [255.; 3], 0.09 + c * 0.04)
        });
        theme.user = color(if dark {
            mix(bg, fg, 0.08 + c * 0.04)
        } else {
            mix(bg, ac, 0.12)
        });
        theme.selected = theme.ink.alpha(if dark { 0.022 } else { 0.19 });
        theme.hover = theme.ink.alpha(if dark { 0.012 } else { 0.13 });
        theme.border = theme.ink.alpha(if dark { 0.035 } else { 0.25 });
        theme
    }
    pub fn presets(dark: bool) -> &'static [(&'static str, [u32; 12])] {
        if dark { glyph::DARK } else { glyph::LIGHT }
    }
    pub fn preset(dark: bool, index: usize) -> Self {
        let Some((_, colors)) = Self::presets(dark).get(index).filter(|_| index > 0) else {
            return Self::new(dark);
        };
        let [
            surface,
            ink,
            under,
            elevated,
            secondary,
            muted,
            success,
            error,
            accent,
            user,
            glaze,
            warning,
        ] = colors.map(Color::srgb);
        Self {
            dark,
            surface,
            ink,
            under,
            elevated,
            secondary,
            muted,
            success,
            error,
            accent,
            user,
            glaze,
            warning,
            border: ink.alpha(if dark { 0.035 } else { 0.25 }),
            project_blue: Self::new(dark).project_blue,
            hover: ink.alpha(if dark { 0.012 } else { 0.13 }),
            selected: ink.alpha(if dark { 0.022 } else { 0.19 }),
            shadow: Self::new(dark).shadow,
        }
    }
    pub fn new(dark: bool) -> Self {
        let pair = |light, night| Color::srgb(if dark { night } else { light });
        let ink = pair(0x18181a, 0xededf0);
        Self {
            dark,
            user: pair(0xdededd, 0x303033),
            elevated: pair(0xfafaf9, 0x242427),
            surface: pair(0xf9f9f8, 0x1a1a1d),
            under: pair(0xf1f1ef, 0x141416),
            ink,
            secondary: pair(0x48484a, 0xb0b0b3),
            muted: pair(0x666667, 0x828285),
            border: ink.alpha(if dark { 0.032 } else { 0.215 }),
            selected: ink.alpha(if dark { 0.022 } else { 0.157 }),
            hover: ink.alpha(if dark { 0.012 } else { 0.103 }),
            success: pair(0x1e7a3a, 0x5fd47f),
            error: pair(0xc0392b, 0xff7b72),
            warning: Color::srgb(Self::presets(dark)[0].1[11]),
            accent: Color::srgb(Self::presets(dark)[0].1[8]),
            project_blue: pair(0x2464c0, 0x356fcd),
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
    pub fn primary(self, base: El) -> El {
        base.gradient(self.ink, self.ink.mix(self.surface, 0.1))
            .hover_fill(self.ink.mix(self.surface, 0.08))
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
pub fn grouped(n: u64) -> String {
    let mut value = n.to_string();
    for i in (1..value.len()).rev().skip(2).step_by(3) {
        value.insert(i, ',')
    }
    value
}

/// Common `.markdown` rules. Use the actual column measure for table sizing;
/// code and wide tables keep their own horizontal scroll area.
pub fn markdown(t: Theme, width: f32, font: TextStyle) -> rune_kit::MarkdownStyle {
    rune_kit::MarkdownStyle::neutral(t.dark)
        .text(t.ink)
        .muted(t.muted)
        .link(t.ink)
        .body_font(font)
        .strong_weight(600.)
        .paragraph_margin(0., 16.)
        .code_margin(16., 16.)
        .code_block(t.under, t.hover)
        .code_block_padding(16., 14.)
        .code_block_radius(10.)
        .inline_code_bg(t.hover)
        .inline_code_pad(5.)
        .syntax_highlight(false)
        .shortcut_keycaps(false)
        .wide_fade(0.)
        .list(24., 6.)
        .table_font(font)
        .table_full_width(true)
        .table_margin(16., 16.)
        .table_radius(0.)
        .table_outline(None)
        .table_column_rules(None)
        .table_header_fill(t.surface)
        .table_header_rule(t.border)
        .table_header_weight(600.)
        .table_rules(t.hover)
        .table_cell_padding(12., 10.)
        .text_width(width)
        .prose_width(width)
}
