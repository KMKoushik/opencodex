use super::*;
use crate::settings::{section, setting};
const COLORS: [(&str, u32); 6] = [
    ("gray", 0x676767),
    ("blue", 0x397be5),
    ("green", 0x32815d),
    ("orange", 0xb96738),
    ("pink", 0xc74795),
    ("purple", 0x7250d8),
];

fn color(a: &Value, v: &Value) -> usize {
    COLORS
        .iter()
        .position(|(key, _)| v["color"] == *key)
        .unwrap_or_else(|| {
            let hash = field(a, "id")
                .bytes()
                .fold(0u32, |n, b| n.wrapping_mul(31).wrapping_add(u32::from(b)));
            (hash % 5 + 1) as usize
        })
}
pub(crate) fn icon(a: &Value, v: &Value, size: f32) -> El {
    let white = rune::Color::srgb(0xffffff);
    let item = v["glyph"].as_str().and_then(|name| {
        glyph::APP_GROUPS
            .iter()
            .flat_map(|(_, items)| items.iter())
            .find(|i| i.0 == name)
    });
    el().size(size, size)
        .center()
        .radius(size * 0.27)
        .fill(rune::Color::srgb(COLORS[color(a, v)].1))
        .child(if let Some((_, svg)) = item {
            symbol(svg, size * 0.66, white)
        } else {
            label(
                &field(a, "title")
                    .chars()
                    .take(1)
                    .collect::<String>()
                    .to_uppercase(),
                size * 0.6,
                500.,
                white,
            )
        })
}
pub(super) fn icon_button(a: &Value, t: Theme, key: &str, size: f32) -> El {
    t.button(key, "Change icon")
        .size(size, size)
        .px(0.)
        .child(icon(a, &a["icon"], size))
        .on_press(|s: &mut State| s.modal(Modal::Icon))
}
fn button(t: Theme, key: &str, name: &str) -> El {
    t.button(key, name)
        .fill(t.hover)
        .child(label(name, 12.5, 500., t.ink))
}
fn primary(t: Theme, key: &str, name: &str) -> El {
    t.button(key, name)
        .fill(t.ink)
        .child(label(name, 13., 500., t.surface))
}
pub(super) fn run_button(
    t: Theme,
    triggers: &serde_json::Map<String, Value>,
    running: &[Value],
    pending: bool,
) -> El {
    let name = (triggers.len() == 1).then(|| triggers.keys().next().unwrap().clone());
    let title = name
        .as_ref()
        .map_or("Run".into(), |name| format!("Run {name}"));
    let disabled = pending
        || name
            .as_ref()
            .is_some_and(|name| running.iter().any(|v| v == name));
    let mut button = t
        .ceramic(t.button("app-run", &title).gap(6.).px(12.))
        .child(symbol(&glyph::Play, 12., t.ink))
        .child(label(&title, 12.5, 500., t.ink));
    if name.is_none() {
        button = button.child(symbol(&glyph::ArrowDown01, 12., t.secondary))
    }
    button
        .disabled(disabled)
        .opacity(if disabled { 0.5 } else { 1. })
        .on_press(move |s: &mut State| {
            if let Some(name) = &name {
                s.change_app(Change::Run(name.clone()))
            } else {
                s.modal(Modal::Run)
            }
        })
}
enum Change {
    Model(Value),
    Icon(Value),
    Run(String),
    Delete,
}
impl State {
    pub(super) fn modal(&mut self, m: Modal) {
        if !self.apps.dialog_open()
            && let Some(b) = &self.browser
        {
            b.freeze(self.wake.clone())
        }
        let Some((_, a)) = self.apps.selected() else {
            return;
        };
        let mut icon = json!({"color":COLORS[color(a,&a["icon"])].0});
        if let Some(glyph) = a["icon"]["glyph"].as_str() {
            icon["glyph"] = json!(glyph)
        }
        let d = self.apps.detail.as_mut().unwrap();
        d.icon = icon;
        d.modal = Some(m);
        d.search = Default::default();
        d.error = None;
    }
    fn close_modal(&mut self) {
        if let Some(d) = &mut self.apps.detail
            && !d.pending
        {
            d.modal = None
        }
    }
    fn change_app(&mut self, change: Change) {
        let Some(d) = &mut self.apps.detail else {
            return;
        };
        if d.pending {
            return;
        }
        let owner = d.owner.clone();
        let id = d.id.clone();
        let target = id.clone();
        let delete = matches!(change, Change::Delete);
        let model = matches!(change, Change::Model(_));
        if matches!(change, Change::Run(_)) {
            d.modal = None
        }
        d.pending = true;
        d.error = None;
        self.request(
            move |api| match change {
                Change::Icon(icon) => {
                    api.put(&format!("/apps/{target}/icon"), json!({"icon":icon}))
                }
                Change::Model(model) => {
                    api.put(&format!("/apps/{target}/model"), json!({"model":model}))
                }
                Change::Delete => api.delete(&format!("/canvases/{target}")),
                Change::Run(name) => {
                    if name.is_empty()
                        || !name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    {
                        return Err("Invalid function name".into());
                    }
                    api.canvas_call(
                        &format!("/canvases/{target}/functions/{name}"),
                        json!({"args":[]}),
                    )
                }
            },
            move |s, r| {
                s.refresh_apps();
                if let Some(d) = &mut s.apps.detail
                    && std::sync::Arc::ptr_eq(&owner, &d.owner)
                {
                    d.pending = false;
                    if let Err(e) = r {
                        d.error = Some(e);
                        s.refresh_runs(&id);
                        return;
                    }
                    if delete {
                        return s.board("Apps");
                    }
                    d.modal = model.then_some(Modal::Model);
                    if model {
                        s.load_app_info()
                    }
                    s.refresh_runs(&id)
                }
            },
        )
    }
}
pub(super) fn settings(s: &State, t: Theme, d: &Detail, a: &Value) -> El {
    let created = a["created"]
        .as_i64()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%-d %b %Y, %H:%M")
                .to_string()
        })
        .unwrap_or_default();
    let directory = s
        .sidebar
        .projects
        .iter()
        .find(|p| p.id == a["projectID"])
        .map_or("", |p| p.canonical.as_str());
    let info = section(t, "App")
        .child(setting(
            t,
            "Icon",
            "",
            icon_button(a, t, "settings-icon", 28.),
        ))
        .child(setting(t, "Name", field(a, "title"), el()))
        .child(setting(
            t,
            "Project",
            directory,
            label(project(s, a), 13., 400., t.ink),
        ))
        .child(setting(
            t,
            "Created",
            &created,
            if a["sessionID"].is_string() {
                button(t, "settings-chat", "Open chat").on_press(State::app_source)
            } else {
                el()
            },
        ))
        .child(setting(t, "Folder", field(a, "path"), el()));
    let model = section(t, "Model").child(setting(
        t,
        model_label(d),
        &format!(
            "{} Used by oc.ask and oc.run unless the code names one.",
            source(d)
        ),
        button(t, "change-model", "Change").on_press(|s: &mut State| s.modal(Modal::Model)),
    ));
    let mut content = section(t, "Functions");
    if list(&a["functions"]).is_empty() {
        content = content.child(setting(
            t,
            "No functions",
            "server.ts exports no functions yet.",
            el(),
        ))
    }
    for (i, name) in list(&a["functions"])
        .iter()
        .filter_map(Value::as_str)
        .enumerate()
    {
        let every = a["triggers"][name]["every"].as_str();
        let mut note = every.map_or("On demand".into(), every_label);
        if let Some(first) = note.get_mut(..1) {
            first.make_ascii_uppercase()
        }
        let busy = list(&a["running"]).iter().any(|v| v == name);
        if busy {
            note.push_str(" · running now")
        } else if let Some(last) = d.runs.iter().find(|run| run["fn"] == name) {
            note.push_str(&format!(
                " · {} {}",
                if last["status"] == "error" {
                    "failed"
                } else {
                    "ran"
                },
                ago(last["ended"]
                    .as_i64()
                    .or_else(|| last["started"].as_i64())
                    .unwrap_or_default())
            ));
            if let Some(interval) = every.and_then(interval_ms)
                && let Some(start) = last["started"].as_i64()
            {
                note.push_str(&format!(
                    " · next {}",
                    ago(start
                        .saturating_add(interval)
                        .max(chrono::Utc::now().timestamp_millis()))
                ))
            }
        } else if d.runs_ready {
            note.push_str(" · never run")
        }
        let target = name.to_owned();
        let run = if every.is_some() {
            button(t, &format!("run-fn-{i}"), "Run")
                .disabled(busy || d.pending)
                .on_press(move |s: &mut State| s.change_app(Change::Run(target.clone())))
        } else {
            el()
        };
        content = content.child(setting(t, name, &note, run))
    }
    col()
        .w_full()
        .h(0.)
        .grow(1.)
        .px(24.)
        .items_center()
        .key("app-settings")
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .w_full()
                .max_w(720.)
                .py(24.)
                .gap(16.)
                .child(info)
                .child(model)
                .child(content),
        )
}
fn interval_ms(value: &str) -> Option<i64> {
    let raw = value.trim();
    let (every, unit) = raw.split_at_checked(raw.len().checked_sub(1)?)?;
    let factor = match unit {
        "m" => 60000.,
        "h" => 3600000.,
        "d" => 86400000.,
        _ => return None,
    };
    let ms = every.trim().parse::<f64>().ok()? * factor;
    (ms.is_finite() && ms >= 60000.).then_some(ms as i64)
}
fn search(t: Theme, d: &Detail, hint: &str) -> El {
    text_input(&d.search, TextStyle::new(13., 400.))
        .key("app-search")
        .w_full()
        .h(32.)
        .px(9.)
        .py(7.)
        .fill(t.under)
        .radius(8.)
        .color(t.ink)
        .placeholder(hint, t.muted)
        .on_edit(|s: &mut State| &mut s.apps.detail.as_mut().unwrap().search)
}
fn picker(t: Theme, d: &Detail, a: &Value, height: f32) -> El {
    let mut grid = col().w_full().gap(3.).child(
        t.button("app-initial", "Initial")
            .size(38., 36.)
            .center()
            .child(icon(a, &json!({"color":d.icon["color"]}), 22.))
            .on_press(|s: &mut State| {
                s.apps
                    .detail
                    .as_mut()
                    .unwrap()
                    .icon
                    .as_object_mut()
                    .unwrap()
                    .remove("glyph");
            }),
    );
    let query = d.search.text.to_lowercase();
    for &(group, items) in glyph::APP_GROUPS {
        let mut line = row().w_full().gap(2.);
        let mut n = 0;
        for &(name, svg) in items {
            if !query.is_empty() {
                let target = format!("{group} {name}").to_lowercase().replace('-', " ");
                if !query.split_whitespace().all(|w| target.contains(w)) {
                    continue;
                }
            }
            if n == 0 {
                grid = grid.child(label(group, 12., 500., t.secondary).py(6.))
            }
            line = line.child(
                t.icon(&format!("symbol-{name}"), name, svg)
                    .size(37., 36.)
                    .fill(if d.icon["glyph"] == name {
                        t.selected
                    } else {
                        t.elevated
                    })
                    .on_press(move |s: &mut State| {
                        s.apps.detail.as_mut().unwrap().icon["glyph"] = json!(name)
                    }),
            );
            n += 1;
            if n % 10 == 0 {
                grid = grid.child(line);
                line = row().w_full().gap(2.)
            }
        }
        if n % 10 != 0 {
            grid = grid.child(line)
        }
    }
    let mut colors = row().gap(4.);
    for (i, (key, _)) in COLORS.iter().enumerate() {
        let mut pick = t
            .button(&format!("app-color-{key}"), key)
            .size(36., 34.)
            .px(0.)
            .center();
        if color(a, &d.icon) == i {
            pick = pick.fill(t.selected).border(1., t.border)
        }
        colors = colors.child(
            pick.child(icon(a, &json!({"color":key,"glyph":d.icon["glyph"]}), 20.))
                .on_press(move |s: &mut State| {
                    s.apps.detail.as_mut().unwrap().icon["color"] = json!(key)
                }),
        )
    }
    col()
        .w_full()
        .gap(9.)
        .child(
            row()
                .gap(12.)
                .center_y()
                .child(icon(a, &d.icon, 48.))
                .child(label(field(a, "title"), 14., 550., t.ink)),
        )
        .child(label("Symbol", 13., 500., t.ink))
        .child(search(t, d, "Search symbols"))
        .child(
            col()
                .w_full()
                .h((height - 395.).clamp(80., 266.))
                .key("app-symbols")
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(grid),
        )
        .child(label("Color", 13., 500., t.ink))
        .child(colors)
        .child(
            row()
                .w_full()
                .gap(8.)
                .child(spacer())
                .child(button(t, "cancel-icon", "Cancel").on_press(State::close_modal))
                .child(
                    primary(t, "save-icon", "Save")
                        .disabled(d.pending)
                        .on_press(|s: &mut State| {
                            s.change_app(Change::Icon(s.apps.detail.as_ref().unwrap().icon.clone()))
                        }),
                ),
        )
}
fn model(t: Theme, d: &Detail, mode: Modal) -> El {
    let current = &d.model["model"];
    let mut content = col()
        .w_full()
        .gap(12.)
        .child(
            label(
                "Used by oc.ask and oc.run unless server.ts names a model.",
                13.,
                400.,
                t.secondary,
            )
            .wrap(),
        )
        .child(
            row()
                .gap(8.)
                .child(
                    button(t, "model-select", model_label(d))
                        .on_press(|s: &mut State| s.modal(Modal::Choices)),
                )
                .child(
                    button(
                        t,
                        "variant-select",
                        current["variant"].as_str().unwrap_or("Default"),
                    )
                    .on_press(|s: &mut State| s.modal(Modal::Thinking)),
                ),
        );
    let mut rows = col().w_full();
    if mode == Modal::Choices {
        content = content.child(search(t, d, "Search models"));
        let q = d.search.text.to_lowercase();
        for (i, v) in d
            .models
            .iter()
            .enumerate()
            .filter(|(_, v)| {
                q.is_empty()
                    || ["name", "providerID", "id"]
                        .iter()
                        .any(|key| field(v, key).to_lowercase().contains(&q))
            })
            .take(100)
        {
            let next = json!({"id":v["id"],"providerID":v["providerID"]});
            let provider = field(v, "providerID");
            rows = rows.child(
                t.button(&format!("app-choice-{i}"), field(v, "name"))
                    .w_full()
                    .child(symbol(glyph::provider(provider), 15., t.secondary))
                    .child(label(field(v, "name"), 13., 450., t.ink))
                    .child(spacer())
                    .child(label(provider, 12., 400., t.muted))
                    .on_press(move |s: &mut State| s.change_app(Change::Model(next.clone()))),
            )
        }
    } else if mode == Modal::Thinking
        && let Some(v) = d
            .models
            .iter()
            .find(|v| v["id"] == current["id"] && v["providerID"] == current["providerID"])
    {
        for (i, variant) in std::iter::once(None)
            .chain(list(&v["variants"]).iter().map(|v| v["id"].as_str()))
            .enumerate()
        {
            let mut m = json!({"id":v["id"],"providerID":v["providerID"]});
            if let Some(var) = variant {
                m["variant"] = json!(var)
            }
            rows = rows.child(
                button(
                    t,
                    &format!("app-thinking-{i}"),
                    variant.unwrap_or("Default"),
                )
                .w_full()
                .on_press(move |s: &mut State| s.change_app(Change::Model(m.clone()))),
            )
        }
    }
    if mode != Modal::Model {
        content = content.child(
            col()
                .w_full()
                .key("app-models")
                .max_h(260.)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(rows),
        )
    }
    let mut actions = row().w_full();
    if d.model["source"] == "app" {
        actions = actions.child(
            button(t, "reset-model", "Use the chat’s model")
                .on_press(|s: &mut State| s.change_app(Change::Model(Value::Null))),
        )
    }
    content
        .child(label(source(d), 13., 400., t.secondary))
        .child(
            actions
                .child(spacer())
                .child(primary(t, "done-model", "Done").on_press(State::close_modal)),
        )
}
pub fn dialog(s: &State, t: Theme, (width, height): (f32, f32)) -> Option<El> {
    let (d, a) = s.apps.selected()?;
    let mode = d.modal?;
    if mode == Modal::Menu {
        let mut menu = col()
            .absolute((width - 190.).max(0.), 94.)
            .w(170.)
            .padding(5.)
            .radius(10.)
            .fill(t.elevated)
            .border(1., t.border)
            .shadow(6., 18., t.shadow);
        for (name, mode, svg) in [
            ("Change model…", Modal::Model, &glyph::Cpu),
            ("Change icon…", Modal::Icon, &glyph::PaintBoard),
            ("Delete app…", Modal::Delete, &glyph::Delete02),
        ] {
            let color = if mode == Modal::Delete {
                t.error
            } else {
                t.ink
            };
            menu = menu.child(
                t.button(name, name)
                    .w_full()
                    .h(30.)
                    .child(symbol(svg, 14., color))
                    .child(label(name, 13., 400., color))
                    .on_press(move |s: &mut State| s.modal(mode)),
            )
        }
        return Some(
            el().absolute(0., 0.)
                .w_full()
                .h_full()
                .child(el().w_full().h_full().on_press(State::close_modal))
                .child(menu),
        );
    }
    let mut card = col()
        .w(440.)
        .gap(12.)
        .padding(20.)
        .fill(t.elevated)
        .radius(16.)
        .border(1., t.border)
        .shadow(6., 18., t.shadow);
    let title = match mode {
        Modal::Menu => "App actions",
        Modal::Run => "Run a function",
        Modal::Icon => "App icon",
        Modal::Delete => "Delete app?",
        _ => "App model",
    };
    card = card.child(
        row()
            .w_full()
            .center_y()
            .child(label(title, 16., 600., t.ink))
            .child(spacer())
            .child(
                t.icon("close-dialog", "Close", &glyph::Cancel01)
                    .on_press(State::close_modal),
            ),
    );
    if let Some(e) = &d.error {
        card = card.child(label(e, 13., 450., t.error).wrap())
    }
    card=match mode{
        Modal::Run=>{
            for name in a["triggers"].as_object().into_iter().flat_map(|v|v.keys()){
                let target=name.clone();
                card=card.child(button(t,name,&format!("Run {name}")).w_full().disabled(list(&a["running"]).iter().any(|v|v==name)).on_press(move|s:&mut State|s.change_app(Change::Run(target.clone()))))
            }
            card
        }
        Modal::Delete=>card.child(text(format!("“{}” stops running. Its code, data, run history, and the agent sessions it started are deleted. Pull requests and other changes it already made stay.",field(a,"title"))).w_full().wrap().color(t.secondary).font(TextStyle::new(14.,400.).lh(20.)))
            .child(row().w_full().gap(8.).child(spacer()).child(button(t,"cancel-delete-app","Cancel").on_press(State::close_modal))
                .child(primary(t,"delete-app","Delete").disabled(d.pending).on_press(|s:&mut State|s.change_app(Change::Delete)))),
        Modal::Icon=>card.child(picker(t,d,a,height)),
        _=>card.child(model(t,d,mode))
    };
    Some(
        col()
            .absolute(0., 0.)
            .w_full()
            .h_full()
            .center()
            .child(
                el().absolute(0., 0.)
                    .w_full()
                    .h_full()
                    .fill(rune::Color::srgb(0).alpha(0.58))
                    .on_press(State::close_modal),
            )
            .child(
                card.max_h((height - 24.).max(140.))
                    .key("app-dialog")
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    }),
            ),
    )
}
