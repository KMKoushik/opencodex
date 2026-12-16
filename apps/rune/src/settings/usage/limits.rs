use super::*;
use rune::Color;

fn countdown(ms: i64) -> String {
    let minutes = (ms as u64).div_ceil(60_000);
    match minutes {
        1440.. => format!("{}d {}h", minutes / 1440, minutes / 60 % 24),
        60.. => format!("{}h {}m", minutes / 60, minutes % 60),
        _ => format!("{minutes}m"),
    }
}
fn window(t: Theme, w: f32, provider: &str, tint: Color, v: &Value, now: i64) -> El {
    let used = v["usedPercent"]
        .as_f64()
        .unwrap_or_default()
        .clamp(0., 100.);
    let left = (100. - used).round();
    let name = v["label"].as_str().unwrap_or_default();
    let limited = v["limited"] == true;
    let narrow = w <= 560.;
    let pad = if narrow { 18. } else { 32. };
    let width = if narrow {
        w - pad * 2. - 2.
    } else {
        ((w - 90.) / 1.36).min(w - 240.)
    };
    let fill = t.elevated.mix(tint, 0.27);
    let mut amount = row()
        .center_y()
        .gap(10.)
        .child(label(
            &format!("{left}%"),
            40.,
            500.,
            if limited { t.error } else { t.ink },
        ))
        .child(label("left", 15., 400., t.muted).mt(12.));
    let mut legend = row()
        .w_full()
        .px(14.)
        .center_y()
        .gap(8.)
        .child(
            el().size(18., 18.)
                .radius(5.)
                .fill(fill)
                .center()
                .child(label("1", 11., 500., t.secondary)),
        )
        .child(label(&format!("{provider} {left}%"), 14., 400., t.ink).shrink())
        .child(spacer());
    if let Some(reset) = v["resetsAt"].as_i64().filter(|&reset| reset > now) {
        let remaining = reset - now;
        if let Some(duration) = v["durationMs"].as_f64().filter(|ms| *ms > remaining as f64) {
            let elapsed = 100. * (1. - remaining as f64 / duration);
            let (title, icon) = if used > elapsed {
                ("Using faster than the limit resets", &glyph::TradeUp)
            } else {
                ("On pace", &glyph::TradeDown)
            };
            let hint = format!(
                "{title}: {}% used with {}% of the window elapsed",
                used.round(),
                elapsed.round()
            );
            amount = amount.child(
                symbol(icon, 18., t.muted)
                    .mt(6.)
                    .label(hint.clone())
                    .help(hint),
            );
        }
        let date = chrono::DateTime::from_timestamp_millis(reset)
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%b %-d, %Y, %-I:%M %p")
                    .to_string()
            })
            .unwrap_or_default();
        legend = legend.child(
            row()
                .center_y()
                .gap(5.)
                .help(format!("Resets {date}"))
                .child(symbol(&glyph::Refresh01, 13., t.secondary))
                .child(label(&countdown(remaining), 13., 400., t.secondary)),
        );
    }
    let mut bar = el()
        .w(width)
        .h(24.)
        .clip_rounded(8.)
        .radius(8.)
        .fill(t.hover)
        .role("meter")
        .label(format!(
            "{provider} {} limit remaining: {left}%",
            name.to_lowercase()
        ));
    let filled = if left > 0. {
        (width * left as f32 / 100.).max(4.)
    } else {
        0.
    };
    for i in 0..((width - filled + 12.) / 10.).ceil() as usize {
        let x = width - 1. - 10. * i as f32;
        if x < 0. {
            break;
        }
        bar = bar.child(
            el().absolute(x, -7.)
                .size(1., 38.)
                .rotate(std::f32::consts::FRAC_PI_4)
                .fill(t.border),
        )
    }
    if filled > 0. {
        let mut remaining = el().size(filled, 24.).center().radius(8.).fill(fill);
        if left >= 8. {
            remaining = remaining.child(label("1", 11., 500., t.secondary))
        }
        bar = bar.child(remaining);
    }
    let card = if narrow { col() } else { row().center_y() };
    card.w_full()
        .px(pad)
        .py(20.75)
        .gap(24.)
        .radius(14.)
        .border(1., t.border)
        .child(
            col()
                .w(if narrow { width } else { w - width - 90. })
                .h(69.)
                .gap(1.)
                .child(label(name, 15., 500., t.ink))
                .child(amount),
        )
        .child(col().w(width).gap(10.).child(bar).child(legend))
}
pub(super) fn view(t: Theme, out: El, v: &Value, w: f32) -> El {
    let Some(providers) = v["providers"].as_array() else {
        return out.child(note(t, "No plan limits returned.").color(t.error));
    };
    if providers.is_empty() {
        return out.child(note(t,"No plan limits to show. Sign in with ChatGPT or add an OpenCode Go key in OpenCode, or sign in to Claude Code, to see your remaining usage here."));
    }
    let now = chrono::Local::now().timestamp_millis();
    let mut all = col().w_full().gap(32.);
    for p in providers {
        let (logo, tint) = match p["id"].as_str() {
            Some("claude") => ("anthropic", Color::srgb(COLORS[3].1)),
            Some("opencode-go") => ("opencode", Color::srgb(COLORS[1].1)),
            _ => ("openai", t.muted),
        };
        let name = p["name"].as_str().unwrap_or_default();
        let windows = p["windows"].as_array().map_or(&[][..], Vec::as_slice);
        let mut group = col().w_full().gap(12.).child(
            row()
                .center_y()
                .h(27.)
                .pb(4.)
                .gap(12.)
                .child(symbol(
                    glyph::provider(logo),
                    20.,
                    if logo == "anthropic" { tint } else { t.ink },
                ))
                .child(label(name, 15., 500., t.ink)),
        );
        if p["error"].is_string() || windows.is_empty() {
            let error = p["error"].as_str();
            group = group.child(
                note(t, error.unwrap_or("This plan reports no usage limits."))
                    .color(if error.is_some() {
                        t.error
                    } else {
                        t.secondary
                    })
                    .w_full()
                    .px(32.)
                    .py(20.)
                    .border(1., t.border)
                    .radius(14.),
            )
        } else {
            for limit in windows {
                group = group.child(window(t, w, name, tint, limit, now))
            }
        }
        all = all.child(group)
    }
    out.child(all)
}
