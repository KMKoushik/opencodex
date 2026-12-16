use super::*;
const PERIODS: [&str; 4] = ["24h", "7d", "30d", "90d"];
pub(super) struct Usage {
    data: Option<Result<Value>>,
    overview: bool,
    tokens: bool,
    period: usize,
    project: Option<usize>,
    picker: bool,
}
impl Default for Usage {
    fn default() -> Self {
        Self {
            data: None,
            overview: false,
            tokens: false,
            period: 2,
            project: None,
            picker: false,
        }
    }
}
impl State {
    pub(super) fn load_usage(&mut self) {
        let u = &mut self.settings.usage;
        u.data = None;
        let (overview, period) = (u.overview, PERIODS[u.period]);
        let project = u
            .project
            .and_then(|i| self.sidebar.projects.get(i))
            .map(|p| p.id.clone());
        self.latest(
            |s| &s.settings.read,
            move |api| {
                if !overview {
                    return api.get("/usage/limits", &[]);
                }
                let zone = iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".into());
                let mut query = vec![("period", period), ("timeZone", &zone)];
                if let Some(project) = &project {
                    query.push(("project", project))
                }
                api.get("/usage/stats", &query)
            },
            |s, r| s.settings.usage.data = Some(r),
        )
    }
}
pub(super) fn tabs(s: &State, t: Theme) -> El {
    segment(
        t,
        "usage-tab",
        &["Limits", "Overview"],
        usize::from(s.settings.usage.overview),
        |s, n| {
            s.settings.usage.overview = n == 1;
            s.load_usage()
        },
    )
}
fn total(v: &Value) -> u64 {
    [
        &v["input"],
        &v["output"],
        &v["reasoning"],
        &v["cache"]["read"],
        &v["cache"]["write"],
    ]
    .into_iter()
    .filter_map(|v| v.as_u64())
    .sum()
}
fn fmt(n: f64, tokens: bool) -> String {
    if !tokens {
        if n > 0. && n < 0.01 {
            return "<$0.01".into();
        }
        return format!("${n:.2}");
    }
    if n >= 1e6 {
        format!("{:.1}M", n / 1e6)
    } else if n >= 1000. {
        format!("{:.1}K", n / 1000.)
    } else {
        format!("{n:.0}")
    }
}
fn chart(t: Theme, v: &Value, tokens: bool, w: f32) -> El {
    let buckets = v["buckets"].as_array().map_or(&[][..], Vec::as_slice);
    let metric = if tokens { "tokens" } else { "cost" };
    let value = |v: &Value| v[metric].as_f64().unwrap_or(0.);
    let max = buckets.iter().map(value).fold(1., f64::max);
    let width = (w - 90.).max(100.) / buckets.len().max(1) as f32;
    let mut chart = col()
        .w_full()
        .h(254.)
        .px(14.)
        .py(16.)
        .border(1., t.border)
        .radius(12.);
    for n in 0..3 {
        chart = chart.child(
            row()
                .w_full()
                .h(96.)
                .child(
                    label(
                        &fmt(max * (1. - n as f64 * 0.5), tokens),
                        11.,
                        400.,
                        t.muted,
                    )
                    .w(50.),
                )
                .child(el().grow(1.).h(1.).fill(t.hover).mt(7.)),
        )
    }
    let mut bars = row().absolute(64., 24.).h(192.);
    let mut dates = row().absolute(64., 224.).w(w - 68.).h(18.);
    for (i, b) in buckets.iter().enumerate() {
        let n = value(b);
        let date = b["start"]
            .as_i64()
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map_or_else(String::new, |d| {
                d.with_timezone(&chrono::Local)
                    .format(if v["unit"] == "hour" {
                        "%H:%M"
                    } else {
                        "%-d %b"
                    })
                    .to_string()
            });
        let hint = format!("{date}: {}", fmt(n, tokens));
        bars = bars.child(
            col()
                .w(width)
                .h(192.)
                .help(hint.clone())
                .label(hint)
                .px((width * 0.12).min(3.))
                .child(spacer())
                .child(
                    el().w_full()
                        .h((n / max * 192.) as f32)
                        .radius(2.)
                        .fill(t.accent),
                ),
        );
        if (buckets.len() - 1 - i).is_multiple_of(buckets.len().div_ceil(5)) {
            dates = dates.child(
                label(&date, 11., 400., t.muted)
                    .absolute(((i as f32 + 0.5) * width - 16.).max(0.), 0.),
            )
        }
    }
    chart.child(bars).child(dates)
}
pub(super) fn view(s: &State, t: Theme, mut out: El, w: f32) -> El {
    let u = &s.settings.usage;
    let mut toolbar = row().w_full().center_y().gap(8.);
    if u.overview {
        let name = u
            .project
            .map_or("All projects", |i| s.sidebar.projects[i].title());
        toolbar = toolbar
            .child(segment(
                t,
                "period",
                &["24h", "7 days", "30 days", "90 days"],
                u.period,
                |s, n| {
                    s.settings.usage.period = n;
                    s.load_usage()
                },
            ))
            .child(
                button(t, "usage-project", name)
                    .w(220.)
                    .child(spacer())
                    .child(symbol(&glyph::ArrowDown01, 14., t.muted))
                    .on_press(|s: &mut State| s.settings.usage.picker = !s.settings.usage.picker),
            )
    }
    out = out.child(
        toolbar.child(spacer()).child(
            t.icon("refresh-usage", "Refresh usage", &glyph::Refresh)
                .on_press(State::load_usage),
        ),
    );
    if u.picker && u.overview {
        let mut menu = group(t)
            .key("usage-projects")
            .max_h(200.)
            .scroll(ScrollSpec {
                stick_bottom: false,
            });
        for i in 0..=s.sidebar.projects.len() {
            let project = i.checked_sub(1);
            let name = project.map_or("All projects", |i| s.sidebar.projects[i].title());
            menu = menu.child(
                t.button(&format!("usage-project-{i}"), name)
                    .w_full()
                    .child(label(name, 13., 400., t.ink))
                    .on_press(move |s: &mut State| {
                        s.settings.usage.picker = false;
                        s.settings.usage.project = project;
                        s.load_usage()
                    }),
            )
        }
        out = out.child(menu)
    }
    let v = match &u.data {
        Some(Ok(data)) => data,
        Some(Err(e)) => return out.child(note(t, e).color(t.error)),
        None => {
            return out.child(note(
                t,
                if u.overview {
                    "Loading usage…"
                } else {
                    "Checking limits…"
                },
            ));
        }
    };
    if !u.overview {
        let Some(providers) = v["providers"].as_array() else {
            return out.child(note(t, "No plan limits returned."));
        };
        if providers.is_empty() {
            return out.child(note(t, "No supported plans are connected."));
        }
        for p in providers {
            let mut g = section(t, p["name"].as_str().unwrap_or("Provider"));
            if let Some(e) = p["error"].as_str() {
                g = g.child(note(t, e).padding(16.).color(t.error))
            }
            if p["windows"].as_array().is_some_and(Vec::is_empty) {
                g = g.child(note(t, "This plan reports no usage limits.").padding(16.))
            }
            for limit in p["windows"].as_array().into_iter().flatten() {
                let Some(percent) = limit["usedPercent"].as_f64() else {
                    continue;
                };
                let left = (100. - percent).clamp(0., 100.);
                g = g.child(setting(
                    t,
                    limit["label"].as_str().unwrap_or_default(),
                    &format!("{left:.0}% left"),
                    el().w(w * 0.5).h(6.).fill(t.hover).radius(3.).child(
                        el().h(6.)
                            .radius(3.)
                            .w(w * 0.005 * left as f32)
                            .fill(t.success),
                    ),
                ))
            }
            out = out.child(g)
        }
        return out;
    }
    let tokens = &v["tokens"];
    let count = total(tokens);
    let models = v["models"].as_array().map_or(&[][..], Vec::as_slice);
    let calls = v["tools"]["calls"].as_f64().unwrap_or_default();
    let cost = v["cost"].as_f64().unwrap_or_default();
    let mut cards = row().w_full().border(1., t.border).radius(12.).h(118.);
    for (n, (title, value, hint)) in [
        (
            "API spend",
            fmt(cost, false),
            format!("{} models", models.len()),
        ),
        (
            "Tokens",
            fmt(count as f64, true),
            if count == 0 {
                "—".into()
            } else {
                format!("{} steps", v["steps"])
            },
        ),
        (
            "Sessions",
            v["sessions"].to_string(),
            format!("{} prompts · {} subagents", v["prompts"], v["subagents"]),
        ),
        (
            "Tool calls",
            calls.to_string(),
            format!(
                "{:.1}% failed",
                100. * v["tools"]["failed"].as_f64().unwrap_or_default() / calls.max(1.)
            ),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        if n != 0 {
            cards = cards.child(el().w(1.).h_full().fill(t.hover))
        }
        cards = cards.child(
            col()
                .w(0.)
                .grow(1.)
                .padding(20.)
                .gap(7.)
                .child(label(title, 13., 500., t.secondary))
                .child(label(&value, 28., 500., t.ink))
                .child(label(&hint, 12., 400., t.muted)),
        )
    }
    let title = format!(
        "{} {}",
        if v["unit"] == "hour" {
            "Hourly"
        } else {
            "Daily"
        },
        if u.tokens { "tokens" } else { "spend" }
    );
    out = out
        .child(el().h(0.))
        .child(cards)
        .child(
            row()
                .pt(16.)
                .w_full()
                .center_y()
                .child(label(&title, 14., 500., t.ink))
                .child(spacer())
                .child(segment(
                    t,
                    "metric",
                    &["Spend", "Tokens"],
                    u.tokens as usize,
                    |s, n| s.settings.usage.tokens = n == 1,
                )),
        )
        .child(chart(t, v, u.tokens, w));
    let mut strip = row().w_full().h(10.);
    let mut legend = row().w_full().gap(8.);
    for (name, v, c) in [
        ("Cache read", &tokens["cache"]["read"], 0x397be5),
        ("Cache write", &tokens["cache"]["write"], 0x7250d8),
        ("Input", &tokens["input"], 0x32815d),
        ("Output", &tokens["output"], 0xcf713c),
        ("Reasoning", &tokens["reasoning"], 0xc74795),
    ] {
        let n = v.as_u64().unwrap_or_default();
        let ratio = n as f32 / count.max(1) as f32;
        let color = rune::Color::srgb(c);
        strip = strip.child(el().h_full().w(w * ratio).fill(color));
        legend = legend.child(
            col()
                .w(0.)
                .grow(1.)
                .gap(6.)
                .child(
                    row()
                        .center_y()
                        .gap(6.)
                        .child(el().size(8., 8.).radius(2.).fill(color))
                        .child(label(name, 12., 400., t.secondary)),
                )
                .child(label(
                    &format!("{}  {:.0}%", fmt(n as f64, true), ratio * 100.),
                    13.,
                    400.,
                    t.ink,
                )),
        )
    }
    out = out
        .child(label("Tokens by type", 14., 500., t.ink).pt(20.))
        .child(strip)
        .child(legend)
        .child(label("Models", 14., 500., t.ink).pt(20.));
    for model in models {
        let amount = model["cost"].as_f64().unwrap_or_default();
        out = out.child(setting(
            t,
            model["name"].as_str().unwrap_or_default(),
            model["provider"].as_str().unwrap_or_default(),
            label(
                &format!(
                    "{}    {:.1}%    {} tokens    {} steps",
                    if model["priced"] == true {
                        fmt(amount, false)
                    } else {
                        "On plan".into()
                    },
                    amount / cost.max(f64::EPSILON) * 100.,
                    total(&model["tokens"]),
                    model["steps"]
                ),
                13.,
                400.,
                t.secondary,
            ),
        ))
    }
    out
}
