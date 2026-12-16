use super::*;
mod chart;
mod limits;
use chart::Report;
const PERIODS: [&str; 4] = ["24h", "7d", "30d", "90d"];
pub(super) struct Usage {
    data: Option<Report>,
    checked: Option<Instant>,
    minute: u64,
    error: Option<String>,
    active: Option<usize>,
    overview: bool,
    tokens: bool,
    period: usize,
    project: Option<String>,
    picker: bool,
}
impl Default for Usage {
    fn default() -> Self {
        Self {
            data: None,
            checked: None,
            minute: 0,
            error: None,
            active: None,
            overview: false,
            tokens: false,
            period: 2,
            project: None,
            picker: false,
        }
    }
}
impl State {
    pub fn poll_usage(&mut self, tx: &mut Tx) -> bool {
        if self.settings.section != "usage" || self.settings.read.is_busy() {
            return false;
        }
        let u = &mut self.settings.usage;
        let Some(checked) = u.checked else {
            return false;
        };
        let elapsed = checked.elapsed();
        if elapsed >= Duration::from_secs(300) {
            self.load_usage();
            return true;
        }
        let minute = elapsed.as_secs() / 60;
        let next = if u.overview { 300 } else { (minute + 1) * 60 };
        tx.wake_after(Duration::from_secs(next).saturating_sub(elapsed));
        std::mem::replace(&mut u.minute, minute) != minute
    }
    pub(super) fn load_usage(&mut self) {
        let u = &mut self.settings.usage;
        u.active = None;
        u.error = None;
        u.picker = false;
        let (overview, period) = (u.overview, PERIODS[u.period]);
        let project = u.project.clone();
        self.latest(
            |s| &s.settings.read,
            move |api| {
                if !overview {
                    return api.get("/usage/limits", &[]).map(Report::new);
                }
                let zone = iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".into());
                let mut query = vec![("period", period), ("timeZone", &zone)];
                if let Some(project) = &project {
                    query.push(("project", project))
                }
                api.get("/usage/stats", &query).map(Report::new)
            },
            |s, r| {
                let u = &mut s.settings.usage;
                u.checked = Some(Instant::now());
                u.minute = 0;
                match r {
                    Ok(data) => u.data = Some(data),
                    Err(e) => u.error = Some(e),
                }
            },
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
            if s.settings.usage.overview == (n == 1) {
                return;
            }
            s.settings.usage = Usage {
                overview: n == 1,
                ..Default::default()
            };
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
        format!("{}M", decimal(n / 1e6))
    } else if n >= 1000. {
        format!("{}K", decimal(n / 1000.))
    } else {
        format!("{n:.0}")
    }
}
fn decimal(n: f64) -> String {
    format!("{n:.1}").trim_end_matches(".0").to_string()
}
fn whole(v: &Value) -> String {
    let mut s = v.as_u64().unwrap_or_default().to_string();
    for i in (1..s.len()).rev().skip(2).step_by(3) {
        s.insert(i, ',')
    }
    s
}
pub(super) fn view(s: &State, t: Theme, mut out: El, w: f32) -> El {
    let u = &s.settings.usage;
    let mut toolbar = row()
        .key(if u.overview {
            "stats-controls"
        } else {
            "limit-controls"
        })
        .w_full()
        .center_y()
        .gap(8.);
    if u.overview {
        let name = u
            .project
            .as_ref()
            .and_then(|id| s.sidebar.projects.iter().find(|p| &p.id == id))
            .map_or("All projects", |p| p.title());
        toolbar = toolbar
            .child(segment(
                t,
                "period",
                &["24h", "7 days", "30 days", "90 days"],
                u.period,
                |s, n| {
                    if s.settings.usage.period == n {
                        return;
                    }
                    s.settings.usage.period = n;
                    s.settings.usage.data = None;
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
    } else if u.data.is_some() {
        let checked = if u.minute == 0 {
            "Checked just now".into()
        } else {
            format!("Checked {}m ago", u.minute)
        };
        toolbar = toolbar.child(label(&checked, 13., 400., t.muted).key("usage-checked"))
    }
    out = out.child(
        toolbar.child(spacer()).child(
            t.icon(
                "refresh-usage",
                if u.overview {
                    "Refresh usage"
                } else {
                    "Refresh limits"
                },
                &glyph::Refresh,
            )
            .on_press(|s: &mut State| {
                if !s.settings.read.is_busy() {
                    s.load_usage()
                }
            }),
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
            if project.is_some_and(|i| s.sidebar.projects[i].id.is_empty()) {
                continue;
            }
            let name = project.map_or("All projects", |i| s.sidebar.projects[i].title());
            menu = menu.child(
                t.button(&format!("usage-project-{i}"), name)
                    .w_full()
                    .child(label(name, 13., 400., t.ink))
                    .on_press(move |s: &mut State| {
                        s.settings.usage.picker = false;
                        s.settings.usage.project = project
                            .and_then(|i| s.sidebar.projects.get(i))
                            .map(|p| p.id.clone());
                        s.settings.usage.data = None;
                        s.load_usage()
                    }),
            )
        }
        out = out.child(menu)
    }
    out = out.child(el().key("usage-space").h(0.));
    if let Some(e) = &u.error {
        out = out.child(note(t, e).key("usage-error").color(t.error))
    }
    let Some(report) = &u.data else {
        return if u.error.is_some() {
            out
        } else {
            out.child(note(
                t,
                if u.overview {
                    "Adding up usage…"
                } else {
                    "Checking limits…"
                },
            ))
        };
    };
    let content = col()
        .key(if u.overview {
            "usage-overview"
        } else {
            "usage-plans"
        })
        .w_full()
        .gap(16.);
    if !u.overview {
        return out.child(limits::view(t, content, &report.data, w));
    }
    out.child(overview(t, u, report, content, w))
}
fn overview(t: Theme, u: &Usage, report: &Report, mut out: El, w: f32) -> El {
    let v = &report.data;
    let tokens = &v["tokens"];
    let count = total(tokens);
    let models = v["models"].as_array().map_or(&[][..], Vec::as_slice);
    let calls = v["tools"]["calls"].as_f64().unwrap_or_default();
    let cost = v["cost"].as_f64().unwrap_or_default();
    let plan: u64 = models
        .iter()
        .filter(|m| m["priced"] == false)
        .map(|m| total(&m["tokens"]))
        .sum();
    let cached = tokens["cache"]["read"].as_u64().unwrap_or(0);
    let input = cached
        + tokens["input"].as_u64().unwrap_or(0)
        + tokens["cache"]["write"].as_u64().unwrap_or(0);
    let mut cards = row().w_full().border(1., t.border).radius(14.).min_h(119.);
    for (n, (title, value, hint)) in [
        (
            "API spend",
            fmt(cost, false),
            if plan > 0 {
                format!("+ {} tokens on plans", fmt(plan as f64, true))
            } else if models.len() == 1 {
                "1 model".into()
            } else {
                format!("{} models", models.len())
            },
        ),
        (
            "Tokens",
            fmt(count as f64, true),
            if input == 0 {
                "—".into()
            } else {
                format!(
                    "{}% of input cached",
                    decimal(100. * cached as f64 / input as f64)
                )
            },
        ),
        (
            "Sessions",
            whole(&v["sessions"]),
            format!(
                "{} prompts · {} subagents",
                fmt(v["prompts"].as_f64().unwrap_or_default(), true),
                fmt(v["subagents"].as_f64().unwrap_or_default(), true)
            ),
        ),
        (
            "Tool calls",
            fmt(calls, true),
            if calls == 0. {
                "—".into()
            } else {
                format!(
                    "{}% failed",
                    decimal(100. * v["tools"]["failed"].as_f64().unwrap_or_default() / calls)
                )
            },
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
                .px(if w < 750. { 10. } else { 22. })
                .py(18.)
                .gap(6.)
                .child(label(title, 13., 500., t.secondary))
                .child(label(&value, 28., 500., t.ink))
                .child(label(&hint, 13., 400., t.muted).w_full().wrap()),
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
    out = out.child(cards);
    if v["steps"] == 0 {
        let period = ["24 hours", "7 days", "30 days", "90 days"][u.period];
        return out.child(
            note(
                t,
                &format!(
                    "No agent activity in the last {period}{}.",
                    if u.project.is_some() {
                        " for this project"
                    } else {
                        ""
                    }
                ),
            )
            .padding(20.)
            .border(1., t.border)
            .radius(14.),
        );
    }
    out = out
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
        .child(chart::plot(t, report, u, w));
    let mut strip = row().w_full().h(14.).clip_rounded(7.);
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
                    &format!("{}  {}%", fmt(n as f64, true), decimal(ratio as f64 * 100.)),
                    15.,
                    400.,
                    t.ink,
                )),
        )
    }
    out = out
        .child(label("Tokens by type", 14., 500., t.ink).pt(30.))
        .child(strip)
        .child(legend)
        .child(label("Models", 14., 500., t.ink).pt(20.));
    out.child(chart::models(t, report, u, w))
}
