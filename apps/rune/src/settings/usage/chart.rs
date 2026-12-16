use super::*;
use rune::Color;
use std::collections::BTreeMap;

struct Series {
    id: String,
    name: String,
    tint: Color,
}
struct Scale {
    series: Vec<Series>,
    max: f64,
    rows: Vec<usize>,
    sum: f64,
}
pub(super) struct Report {
    pub data: Value,
    scales: [Scale; 2],
    dates: Vec<(String, String)>,
}
fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn value(v: &Value, tokens: bool) -> f64 {
    v[if tokens { "tokens" } else { "cost" }]
        .as_f64()
        .unwrap_or_default()
}
fn amount(m: &Value, tokens: bool) -> f64 {
    if tokens {
        total(&m["tokens"]) as f64
    } else {
        value(m, false)
    }
}
impl Report {
    // Build both metrics on the read worker. Hover and metric changes should
    // not sort the model table, resolve time zones or aggregate the period.
    pub(super) fn new(data: Value) -> Self {
        let hourly = data["unit"] == "hour";
        let dates = array(&data["buckets"])
            .iter()
            .map(|b| {
                b["start"]
                    .as_i64()
                    .and_then(chrono::DateTime::from_timestamp_millis)
                    .map(|time| {
                        let date = time.with_timezone(&chrono::Local);
                        (
                            date.format(if hourly { "%H:00" } else { "%-d %b" })
                                .to_string(),
                            date.format(if hourly { "%a %-I:%M %p" } else { "%a, %b %-d" })
                                .to_string(),
                        )
                    })
                    .unwrap_or_default()
            })
            .collect();
        let scales = [false, true].map(|tokens| {
            let mut sums = BTreeMap::new();
            let mut peak = 0_f64;
            for b in array(&data["buckets"]) {
                peak = peak.max(value(b, tokens));
                for (id, item) in b["providers"].as_object().into_iter().flatten() {
                    *sums.entry(id).or_insert(0_f64) += value(item, tokens);
                }
            }
            let mut sorted = sums
                .into_iter()
                .filter(|(_, v)| *v > 0.)
                .collect::<Vec<_>>();
            sorted.sort_by(|a, b| b.1.total_cmp(&a.1));
            let mut spare = [5, 4, 0].into_iter().cycle();
            let mut used = [false; 6];
            let series = sorted
                .into_iter()
                .map(|(id, _)| {
                    let primary = match id.as_str() {
                        "anthropic" | "claude-agent" | "claude-code" => Some(3),
                        "openai" => Some(2),
                        "google-vertex" | "google" => Some(1),
                        _ => None,
                    };
                    let color = primary
                        .filter(|&i| !used[i])
                        .unwrap_or_else(|| spare.next().unwrap());
                    used[color] = true;
                    let name = array(&data["providers"])
                        .iter()
                        .find(|p| p["id"].as_str() == Some(id))
                        .and_then(|p| p["name"].as_str())
                        .unwrap_or(id);
                    Series {
                        id: id.clone(),
                        name: name.into(),
                        tint: Color::srgb(COLORS[color].1),
                    }
                })
                .collect();
            let max = if peak > 0. {
                let base = 10_f64.powf(peak.log10().floor());
                [1., 2., 5., 10.]
                    .into_iter()
                    .map(|n| n * base)
                    .find(|v| *v >= peak)
                    .unwrap_or(peak)
            } else {
                1.
            };
            let models = array(&data["models"]);
            let mut rows = (0..models.len()).collect::<Vec<_>>();
            rows.sort_by(|&a, &b| {
                amount(&models[b], tokens).total_cmp(&amount(&models[a], tokens))
            });
            let sum = models.iter().map(|v| amount(v, tokens)).sum();
            Scale {
                series,
                max,
                rows,
                sum,
            }
        });
        Self {
            data,
            dates,
            scales,
        }
    }
}
fn swatch(t: Theme, item: &Series) -> El {
    row()
        .gap(6.)
        .center_y()
        .child(el().size(9., 9.).radius(2.).fill(item.tint))
        .child(label(&item.name, 12., 400., t.secondary).shrink())
}
fn tooltip(t: Theme, scale: &Scale, b: &Value, date: &str, tokens: bool) -> El {
    let cost = fmt(value(b, false), false);
    let count = format!("{} tokens", fmt(value(b, true), true));
    let (primary, secondary) = if tokens { (count, cost) } else { (cost, count) };
    let mut out = col()
        .key("usage-tip")
        .w(200.)
        .px(12.)
        .py(10.)
        .gap(6.)
        .fill(t.elevated)
        .border(1., t.border)
        .radius(10.)
        .shadow(3., 10., t.shadow)
        .child(label(date, 12., 400., t.secondary))
        .child(
            row()
                .w_full()
                .center_y()
                .child(label(&primary, 15., 500., t.ink))
                .child(spacer())
                .child(label(&secondary, 12., 400., t.muted)),
        );
    for item in &scale.series {
        let v = &b["providers"][&item.id];
        if value(v, true) > 0. {
            out = out.child(
                row()
                    .w_full()
                    .center_y()
                    .child(swatch(t, item))
                    .child(spacer())
                    .child(label(&fmt(value(v, tokens), tokens), 12., 400., t.ink)),
            )
        }
    }
    out
}
fn activate(s: &mut State, i: usize, on: bool) {
    let active = &mut s.settings.usage.active;
    if on {
        *active = Some(i)
    } else if *active == Some(i) {
        *active = None
    }
}
pub(super) fn plot(t: Theme, r: &Report, u: &Usage, w: f32) -> El {
    let buckets = array(&r.data["buckets"]);
    let n = buckets.len();
    let scale = &r.scales[u.tokens as usize];
    let step = if r.data["unit"] == "hour" {
        6
    } else if n <= 7 {
        1
    } else if n <= 30 {
        7
    } else {
        15
    };
    let mut out = col()
        .w_full()
        .gap(12.)
        .px(22.)
        .pt(18.)
        .pb(14.)
        .border(1., t.border)
        .radius(14.);
    if scale.series.len() > 1 {
        let mut legend = row().w_full().gap(16.).min_h(18.).wrap();
        for item in &scale.series {
            legend = legend.child(swatch(t, item))
        }
        out = out.child(legend)
    }
    let axis = if u.tokens { 46. } else { 36. };
    let width = (w - 46. - axis) / n.max(1) as f32;
    let mut plot = col().key("usage-plot").w_full().h(220.);
    for j in 0..3 {
        let at = 99. * j as f32;
        let v = scale.max * (1. - 0.5 * j as f64);
        let tick = if u.tokens {
            fmt(v, true)
        } else if v >= 1000. {
            format!("${}", fmt(v, true))
        } else {
            format!(
                "${}",
                fmt(v, false)
                    .trim_start_matches('$')
                    .trim_end_matches(".00")
            )
        };
        plot = plot.child(
            row()
                .absolute(0., at - 7.)
                .w_full()
                .center_y()
                .child(
                    row()
                        .w(axis)
                        .pr(10.)
                        .child(spacer())
                        .child(label(&tick, 11., 400., t.muted)),
                )
                .child(el().grow(1.).h(1.).fill(t.border)),
        )
    }
    let mut bars = row().key("usage-bars").absolute(axis, 0.).h(198.);
    for (i, b) in buckets.iter().enumerate() {
        let active = u.active == Some(i);
        let (date, title) = &r.dates[i];
        let mut bar = col()
            .w(width)
            .h(198.)
            .px(if n > 30 { 0.5 } else { 1.5 })
            .key(format!("usage-bar-{i}"))
            .focusable(true)
            .label(format!(
                "{title}: {}{}",
                fmt(value(b, u.tokens), u.tokens),
                if u.tokens { " tokens" } else { "" }
            ))
            .on_hover_change(move |s: &mut State, on, _| activate(s, i, on))
            .on_focus_within_change(move |s: &mut State, on, _| activate(s, i, on))
            .child(spacer());
        if active {
            bar = bar.fill(t.hover)
        }
        for item in scale.series.iter().rev() {
            let amount = value(&b["providers"][&item.id], u.tokens);
            if amount > 0. {
                bar = bar.child(
                    el().w_full()
                        .h((amount / scale.max * 198.).max(1.) as f32)
                        .fill(if active {
                            item.tint
                        } else {
                            t.surface.mix(item.tint, 0.65)
                        }),
                )
            }
        }
        bars = bars.child(bar);
        if (n - 1 - i).is_multiple_of(step) {
            plot = plot.child(
                label(date, 11., 400., t.muted)
                    .key(format!("tick-{i}"))
                    .w(40.)
                    .absolute((axis + (i as f32 + 0.5) * width - 16.).min(w - 86.), 204.),
            )
        }
    }
    plot = plot.child(bars);
    if let Some(i) = u.active
        && let Some(b) = buckets.get(i)
    {
        let x = axis + (i as f32 + 0.5) * width;
        let left = if i < n / 2 { x + 14. } else { x - 214. };
        plot = plot.child(
            tooltip(t, scale, b, &r.dates[i].1, u.tokens)
                .absolute(left.clamp(0., (w - 244.).max(0.)), 4.),
        )
    }
    out.child(plot)
}
fn model_row(t: Theme, w: f32, tokens: bool, m: Option<&Value>, sum: f64) -> El {
    let header = m.is_none();
    let v = m.unwrap_or(&Value::Null);
    let share = if sum > 0. {
        amount(v, tokens) / sum
    } else {
        0.
    };
    let ink = if header { t.muted } else { t.ink };
    let size = if header { 12. } else { 13. };
    let cell = |title: &str, s: &str, width: f32| {
        row().w(width).center_y().child(spacer()).child(label(
            if header { title } else { s },
            size,
            400.,
            ink,
        ))
    };
    let mut out = row().w_full().h(if header { 36. } else { 57. }).center_y();
    let mut model = row().w(0.).grow(1.).gap(10.).center_y();
    if header {
        model = model.child(label("Model", 12., 500., t.muted))
    } else {
        model = model
            .child(symbol(
                glyph::provider(v["providerID"].as_str().unwrap_or_default()),
                18.,
                t.ink,
            ))
            .child(
                col()
                    .w(0.)
                    .grow(1.)
                    .gap(3.)
                    .child(
                        label(v["name"].as_str().unwrap_or_default(), 13., 400., t.ink).truncate(),
                    )
                    .child(
                        label(
                            v["provider"].as_str().unwrap_or_default(),
                            12.,
                            400.,
                            t.muted,
                        )
                        .truncate(),
                    ),
            )
    }
    let cost = if v["priced"] == false {
        "Plan".into()
    } else {
        fmt(value(v, false), false)
    };
    out = out
        .child(model)
        .child(cell("Spend", &cost, (w * 0.13).max(70.)));
    if w > 530. {
        let title = if tokens {
            "Share of tokens"
        } else {
            "Share of spend"
        };
        let mut meter = row().w(w * 0.24).center_y().child(spacer());
        if !header {
            let length = (w * 0.24 - 88.).min(126.);
            meter = meter.child(
                el().size(length, 6.).radius(3.).fill(t.hover).child(
                    el().size(length * share as f32, 6.)
                        .radius(3.)
                        .fill(t.secondary),
                ),
            )
        }
        out = out.child(meter.child(cell(
            title,
            &format!("{}%", decimal(share * 100.)),
            if header { 112. } else { 62. },
        )))
    }
    out = out.child(cell(
        "Tokens",
        &fmt(total(&v["tokens"]) as f64, true),
        (w * 0.13).max(70.),
    ));
    if w >= 680. {
        out = out.child(cell("Steps", &whole(&v["steps"]), w * 0.12))
    }
    col()
        .w_full()
        .child(out)
        .child(el().w_full().h(1.).fill(t.hover))
}
pub(super) fn models(t: Theme, r: &Report, u: &Usage, w: f32) -> El {
    let tokens = u.tokens;
    let scale = &r.scales[tokens as usize];
    col()
        .w_full()
        .child(model_row(t, w, tokens, None, scale.sum))
        .child(
            col()
                .w_full()
                .growth(Default::default())
                .virtual_rows(
                    scale.rows.len(),
                    58.,
                    |_: &State, i| format!("usage-model-{i}").into(),
                    move |s: &State, i| {
                        let Some(report) = &s.settings.usage.data else {
                            return col();
                        };
                        let scale = &report.scales[tokens as usize];
                        let m = scale
                            .rows
                            .get(i)
                            .and_then(|&j| report.data["models"].get(j));
                        model_row(t, w, tokens, m, scale.sum)
                    },
                )
                .virtual_rows_version((tokens, u.checked, w.to_bits(), t.dark)),
        )
}
