//! Gateway-backed app index, embedded canvas and run history.
use crate::{State, Update, browser, theme::*};
use rune::{
    El, Key, KeyEvent, Latest, ScrollSpec, TextEdit, TextStyle, col, el, row, text, text_input,
};
use serde_json::{Value, json};
mod controls;
pub use controls::dialog;
pub(crate) use controls::icon;

#[derive(Default)]
pub struct Apps {
    pub read: Latest<Update>,
    pub detail_read: Latest<Update>,
    pub preview: Latest<Update>,
    pub logs: Latest<Update>,
    pub ready: bool,
    items: Vec<Value>,
    error: Option<String>,
    version: u64,
    pub detail: Option<Detail>,
}
#[derive(Default)]
pub struct Detail {
    owner: std::sync::Arc<()>,
    index: usize,
    id: String,
    tab: usize,
    model: Value,
    models: Vec<Value>,
    files: Vec<(String, crate::editor::ReadOnly)>,
    file: usize,
    code_error: Option<String>,
    show_runs: bool,
    runs: Vec<Value>,
    runs_ready: bool,
    runs_error: Option<String>,
    opened: std::collections::HashSet<String>,
    modal: Option<Modal>,
    search: TextEdit,
    icon: Value,
    pending: bool,
    error: Option<String>,
}
#[derive(Clone, Copy, PartialEq)]
enum Modal {
    Menu,
    Icon,
    Model,
    Choices,
    Thinking,
    Delete,
    Run,
}
impl Apps {
    pub fn code_mut(&mut self) -> Option<&mut crate::editor::ReadOnly> {
        let d = self.detail.as_mut()?;
        if d.tab != 2 || d.modal.is_some() {
            return None;
        }
        Some(&mut d.files.get_mut(d.file)?.1)
    }
    pub fn showing(&self, id: &str) -> bool {
        self.detail.as_ref().is_some_and(|d| d.id == id)
    }
    pub fn reset(&mut self) {
        self.preview.cancel();
        self.detail_read.cancel();
        self.logs.cancel();
        self.detail = None;
    }
    fn selected(&self) -> Option<(&Detail, &Value)> {
        let d = self.detail.as_ref()?;
        Some((d, self.items.get(d.index)?))
    }
    pub fn dialog_open(&self) -> bool {
        self.detail.as_ref().is_some_and(|d| d.modal.is_some())
    }
}
fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn project<'a>(s: &'a State, a: &Value) -> &'a str {
    s.sidebar
        .projects
        .iter()
        .find(|p| p.id == a["projectID"])
        .map_or("", |p| p.title())
}
pub(crate) fn ago(ms: i64) -> String {
    let delta = ms.saturating_sub(chrono::Utc::now().timestamp_millis());
    // Intl.RelativeTimeFormat callers round signed values toward +∞ at ties.
    let seconds = delta.saturating_add(500).div_euclid(1000);
    let (size, unit) = match seconds.unsigned_abs() {
        ..60 => return "just now".into(),
        60..3600 => (60, "min"),
        3600..86400 => (3600, "hr"),
        _ => (86400, "days"),
    };
    let count = (seconds + size / 2).div_euclid(size).unsigned_abs();
    match (delta > 0, count, unit) {
        (true, 1, "days") => "tomorrow".into(),
        (false, 1, "days") => "yesterday".into(),
        (true, _, _) => format!("in {count} {unit}"),
        _ => format!("{count} {unit} ago"),
    }
}
fn duration(run: &Value) -> String {
    let end = run["ended"]
        .as_i64()
        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
    let ms = end
        .saturating_sub(run["started"].as_i64().unwrap_or(end))
        .max(0);
    match ms {
        ..1000 => format!("{ms} ms"),
        1000..60000 => format!("{:.1} s", ms as f64 / 1000.),
        _ => format!("{} min", ms.saturating_add(30000) / 60000),
    }
}
fn status(a: &Value) -> String {
    if a["error"].is_string() {
        return "Failed to load".into();
    }
    let running = list(&a["running"]);
    if !running.is_empty() {
        return format!(
            "Running {}",
            running
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    let last = &a["lastRun"];
    let Some(time) = last["started"].as_i64() else {
        return "Never run".into();
    };
    format!(
        "{} {}",
        if last["status"] == "error" {
            "Failed"
        } else {
            "Ran"
        },
        ago(time)
    )
}
fn every_label(v: &str) -> String {
    match v {
        "1d" => "daily".into(),
        "1h" => "hourly".into(),
        "7d" => "weekly".into(),
        _ => format!("every {v}"),
    }
}
fn schedule(a: &Value) -> String {
    let Some(triggers) = a["triggers"].as_object().filter(|m| !m.is_empty()) else {
        return "On demand".into();
    };
    let mut seen = std::collections::HashSet::new();
    triggers
        .values()
        .map(|v| field(v, "every"))
        .filter(|v| seen.insert(*v))
        .map(every_label)
        .collect::<Vec<_>>()
        .join(", ")
}
fn model_label(d: &Detail) -> &str {
    let m = &d.model["model"];
    d.models
        .iter()
        .find(|v| v["providerID"] == m["providerID"] && v["id"] == m["id"])
        .map(|v| field(v, "name"))
        .or(m["id"].as_str())
        .unwrap_or("No model")
}
fn source(d: &Detail) -> &str {
    match field(&d.model, "source") {
        "app" => "Picked for this app.",
        "chat" => "Following the chat that made this app.",
        "default" => "OpenCode’s default model.",
        _ => "No model is available.",
    }
}
impl State {
    fn update_running(&self) {
        if let Some(b) = &self.browser {
            b.running(&self.apps.items)
        }
    }
    pub fn refresh_apps(&mut self) {
        self.latest(
            |s| &s.apps.read,
            |api| {
                let mut items: Vec<Value> = api.get("/apps", &[])?;
                items.sort_by_key(|a| std::cmp::Reverse(a["created"].as_u64()));
                Ok(items)
            },
            |s, result| {
                let a = &mut s.apps;
                a.ready = true;
                match result {
                    Ok(items) => {
                        a.error = None;
                        a.items = items;
                        a.version += 1;
                        if let Some(d) = &mut a.detail {
                            if let Some(index) = a.items.iter().position(|item| item["id"] == d.id)
                            {
                                d.index = index
                            } else {
                                a.reset();
                                s.park_browser()
                            }
                        }
                        s.update_running();
                    }
                    Err(e) => a.error = Some(e),
                }
            },
        )
    }
    fn open_app(&mut self, id: String) {
        let Some(index) = self.apps.items.iter().position(|item| item["id"] == id) else {
            return;
        };
        self.board("Apps");
        self.apps.detail = Some(Detail {
            index,
            id,
            ..Default::default()
        });
        self.load_app_info();
        self.app_tab(0)
    }
    fn load_app_info(&mut self) {
        let Some(d) = &self.apps.detail else { return };
        let id = d.id.clone();
        self.latest(
            |s| &s.apps.detail_read,
            move |api| {
                let model: Value = api.get(&format!("/apps/{id}/model"), &[])?;
                let mut catalog: Value =
                    api.get("/models", &[("directory", field(&model, "directory"))])?;
                let models = list(&catalog["data"].take())
                    .iter()
                    .filter(|v| v["enabled"] == true)
                    .cloned()
                    .collect();
                Ok((model, models))
            },
            |s, r| {
                if let Some(d) = &mut s.apps.detail {
                    match r {
                        Ok((model, models)) => {
                            d.model = model;
                            d.models = models
                        }
                        Err(e) => d.error = Some(e),
                    }
                }
            },
        )
    }
    pub fn app_tab(&mut self, index: usize) {
        self.park_browser();
        self.apps.preview.cancel();
        let Some(d) = &mut self.apps.detail else {
            return;
        };
        d.tab = index;
        d.modal = None;
        d.error = None;
        let id = d.id.clone();
        match index {
            0 => self.latest(
                |s| &s.apps.preview,
                move |api| browser::canvas(api, &id),
                |s, r| {
                    if let Some(d) = &mut s.apps.detail {
                        match r {
                            Ok(c) => s.browser = Some(browser::Browser::new(s.headless, Some(c))),
                            Err(e) => d.error = Some(e),
                        }
                    }
                },
            ),
            1 => self.refresh_runs(&id),
            _ => self.load_app_code(id),
        }
    }
    pub fn refresh_app_detail(&mut self, runs: bool, source: bool) {
        let Some(d) = &self.apps.detail else { return };
        let id = d.id.clone();
        let code = d.tab == 2;
        if runs {
            self.refresh_runs(&id)
        }
        if source && code {
            self.load_app_code(id)
        }
    }
    fn load_app_code(&mut self, id: String) {
        self.latest(
            |s| &s.apps.preview,
            move |api| {
                let files: Value = api.get(&format!("/canvases/{id}/files"), &[])?;
                let mut result: Vec<_> = files["files"]
                    .as_array()
                    .ok_or("Missing app files")?
                    .iter()
                    .map(|v| {
                        let name = field(v, "name");
                        (
                            name.to_owned(),
                            crate::editor::ReadOnly::new(name, field(v, "text")),
                        )
                    })
                    .collect();
                result.sort_by_cached_key(|(name, _)| {
                    let rank = match name.as_str() {
                        "app.tsx" => 0,
                        "server.ts" => 1,
                        _ => 2,
                    };
                    (rank, name.to_lowercase())
                });
                Ok(result)
            },
            |s, result| {
                if let Some(d) = &mut s.apps.detail {
                    match result {
                        Ok(mut files) => {
                            d.code_error = None;
                            let prior = d.file;
                            let active = d.files.get(prior).map(|(name, _)| name);
                            d.file = files
                                .iter()
                                .position(|(name, _)| Some(name) == active)
                                .unwrap_or(0);
                            if let Some((name, next)) = files.get_mut(d.file)
                                && let Some((old, previous)) = d.files.get_mut(prior)
                                && old == name
                            {
                                next.restore(previous)
                            }
                            d.files = files;
                            s.apps.version += 1;
                        }
                        Err(e) => d.code_error = Some(e),
                    }
                }
            },
        );
    }
    pub fn refresh_runs(&mut self, id: &str) {
        let Some(d) = &self.apps.detail else { return };
        if d.id != id || !d.show_runs && d.tab != 1 {
            return;
        }
        let path = format!("/apps/{id}/runs");
        self.latest(
            |s| &s.apps.logs,
            move |api| api.get::<Vec<Value>>(&path, &[]),
            |s, r| {
                if let Some(d) = &mut s.apps.detail {
                    match r {
                        Ok(runs) => {
                            d.runs_ready = true;
                            d.runs_error = None;
                            let ids: std::collections::HashSet<_> =
                                runs.iter().map(|r| field(r, "id")).collect();
                            d.opened.retain(|key| ids.contains(key.as_str()));
                            d.runs = runs;
                            s.apps.version += 1;
                        }
                        Err(e) => d.runs_error = Some(e),
                    }
                }
            },
        )
    }
    fn app_source(&mut self) {
        if let Some((_, a)) = self.apps.selected()
            && let Some(id) = a["sessionID"].as_str()
        {
            self.session_link(&format!("opencodex://session/{id}"));
        }
    }
    pub fn app_key(&mut self, e: &KeyEvent) -> bool {
        if self.board.title != Some("Apps") || self.settings.active() {
            return false;
        }
        if let Some(d) = &mut self.apps.detail
            && let Some(modal) = d.modal
        {
            if e.key == Key::Escape && !d.pending {
                d.modal = matches!(modal, Modal::Choices | Modal::Thinking).then_some(Modal::Model);
                return true;
            }
            return matches!(e.key, Key::Command('w'));
        }
        false
    }
}
pub fn sidebar(s: &State, t: Theme) -> El {
    let mut out = col().w_full();
    let selected = s.apps.detail.as_ref().map(|d| d.id.as_str());
    let mut count = 0;
    let extra = s
        .apps
        .detail
        .as_ref()
        .filter(|d| d.index >= 5)
        .map(|d| (d.index, &s.apps.items[d.index]));
    for (i, a) in s.apps.items.iter().take(5).enumerate().chain(extra) {
        count += 1;
        let id = field(a, "id").to_owned();
        let title = field(a, "title");
        let mut item = t
            .button(&format!("app-link-{i}"), title)
            .w_full()
            .h(30.)
            .pl(30.)
            .child(controls::icon(a, &a["icon"], 16.))
            .child(label(title, 13., 400., t.ink).grow(1.));
        if Some(id.as_str()) == selected {
            item = item.fill(t.selected)
        }
        if !list(&a["running"]).is_empty() {
            item = item.child(symbol(&glyph::Refresh, 12., t.muted))
        } else if a["error"].is_string() || a["lastRun"]["status"] == "error" {
            item = item.child(symbol(&glyph::InformationCircle, 12., t.error))
        }
        out = out.child(item.on_press(move |s: &mut State| s.open_app(id.clone())))
    }
    if count < s.apps.items.len() {
        out = out.child(
            t.button("all-apps", "All apps")
                .pl(30.)
                .child(label("All apps", 13., 400., t.secondary))
                .on_press(|s: &mut State| s.board("Apps")),
        )
    }
    out
}
fn tile(s: &State, t: Theme, i: usize, width: f32) -> El {
    let a = &s.apps.items[i];
    let id = field(a, "id").to_owned();
    let title = field(a, "title");
    t.button(&format!("app-{i}"), title)
        .w(width)
        .h(93.)
        .radius(13.)
        .gap(12.)
        .px(14.)
        .fill(t.elevated)
        .border(1., t.hover)
        .child(controls::icon(a, &a["icon"], 36.))
        .child(
            col()
                .w(0.)
                .grow(1.)
                .gap(5.)
                .child(label(title, 13.5, 550., t.ink))
                .child(label(&status(a), 12.5, 400., t.secondary))
                .child(
                    row()
                        .w_full()
                        .pt(3.)
                        .child(label(&schedule(a), 12., 400., t.muted))
                        .child(spacer())
                        .child(label(project(s, a), 12., 400., t.muted)),
                ),
        )
        .on_press(move |s: &mut State| s.open_app(id.clone()))
}
pub fn view(s: &State, t: Theme, space: f32) -> Option<El> {
    let apps = &s.apps;
    if let Some((d, a)) = apps.selected() {
        return Some(detail(s, t, d, a, space));
    }
    if let Some(error) = &apps.error {
        return Some(
            t.button("retry-apps", "Retry")
                .child(label(error, 13., 400., t.error))
                .on_press(State::refresh_apps),
        );
    }
    if !apps.ready {
        return Some(label("Loading apps…", 13., 400., t.muted).padding(24.));
    }
    let count = apps.items.len();
    if count == 0 {
        return None;
    }
    let width = (space.min(1080.) - 48.).max(1.);
    let cols = (((width + 12.) / 272.) as usize).max(1);
    let tile_width = (width + 12.) / cols as f32 - 12.;
    let summary = format!("{count} app{}", if count == 1 { "" } else { "s" });
    Some(
        col()
            .key("apps-index")
            .w_full()
            .h(0.)
            .grow(1.)
            .items_center()
            .child(
                col()
                    .w(width)
                    .h_full()
                    .pt(24.)
                    .child(label("Apps", 20., 600., t.ink))
                    .child(label(&summary, 13., 400., t.muted).pt(5.).pb(19.))
                    .child(
                        col()
                            .w_full()
                            .h(0.)
                            .grow(1.)
                            .key("apps-grid")
                            .scroll(ScrollSpec {
                                stick_bottom: false,
                            })
                            .child(
                                col()
                                    .w_full()
                                    .growth(Default::default())
                                    .virtual_rows(
                                        count.div_ceil(cols),
                                        105.,
                                        |_: &State, n| format!("apps-row-{n}").into(),
                                        move |s: &State, n| {
                                            let mut line = row().w_full().gap(12.).pb(12.);
                                            for i in
                                                n * cols..((n + 1) * cols).min(s.apps.items.len())
                                            {
                                                line = line.child(tile(s, t, i, tile_width))
                                            }
                                            line
                                        },
                                    )
                                    .virtual_rows_version(apps.version * 16 + cols as u64),
                            ),
                    ),
            ),
    )
}
fn detail(s: &State, t: Theme, d: &Detail, a: &Value, width: f32) -> El {
    let mut summary = status(a);
    if a["triggers"].as_object().is_some_and(|obj| !obj.is_empty())
        && list(&a["running"]).is_empty()
    {
        summary.push_str(&format!(" · {}", schedule(a)))
    }
    let mut meta = row()
        .center_y()
        .gap(5.)
        .child(label(&summary, 12., 400., t.muted));
    if let Some(i) = s
        .sidebar
        .projects
        .iter()
        .position(|p| p.id == a["projectID"])
    {
        meta = meta
            .child(label("·", 12., 400., t.muted))
            .child(s.sidebar.icon(i, t, 14.))
            .child(label(s.sidebar.projects[i].title(), 12., 400., t.muted))
    }
    let mut tabs = row().center_y().h(30.).radius(9.).padding(2.).fill(t.under);
    for (i, name) in ["App", "Settings", "Code"].iter().enumerate() {
        tabs = tabs.child(
            t.button(&format!("app-tab-{i}"), name)
                .h(26.)
                .fill(if i == d.tab { t.selected } else { t.under })
                .child(label(name, 12., 500., t.ink))
                .on_press(move |s: &mut State| {
                    if i != s.apps.detail.as_ref().unwrap().tab {
                        s.app_tab(i)
                    }
                }),
        )
    }
    let mut header = row()
        .w_full()
        .h(66.)
        .px(20.)
        .center_y()
        .gap(10.)
        .child(controls::icon_button(a, t, "app-icon", 32.))
        .child(
            col()
                .w(0.)
                .grow(1.)
                .gap(1.)
                .child(label(field(a, "title"), 15., 600., t.ink))
                .child(
                    meta.child(label("·", 12., 400., t.muted)).child(
                        t.button("app-model", "Change model")
                            .px(2.)
                            .h(20.)
                            .child(label(model_label(d), 12., 400., t.muted))
                            .on_press(|s: &mut State| s.modal(Modal::Model)),
                    ),
                ),
        )
        .child(tabs);
    if a["sessionID"].is_string() && width > 635. {
        header = header.child(
            t.button("app-chat", "Open chat")
                .child(symbol(&glyph::Message01, 13., t.secondary))
                .child(label("Open chat", 12., 500., t.secondary))
                .on_press(State::app_source),
        )
    }
    if let Some(triggers) = a["triggers"].as_object().filter(|v| !v.is_empty()) {
        header = header.child(controls::run_button(
            t,
            triggers,
            list(&a["running"]),
            d.pending,
        ))
    }
    header = header.child(
        t.icon("app-actions", "App actions", &glyph::MoreHorizontal)
            .on_press(|s: &mut State| s.modal(Modal::Menu)),
    );
    let mut out = col()
        .key(format!("app-detail-{}", d.id))
        .w_full()
        .h(0.)
        .grow(1.)
        .child(header)
        .child(el().w_full().h(1.).fill(t.border));
    if let Some(e) = d.error.as_deref().or(a["error"].as_str()) {
        out = out.child(
            label(e, 13., 400., t.error)
                .key("app-error")
                .wrap_anywhere()
                .padding(10.),
        )
    }
    out = out.child(match d.tab {
        0 if s.browser.is_some() => browser::view(s, t),
        0 => el()
            .grow(1.)
            .child(label("Loading…", 13., 400., t.muted).padding(20.)),
        1 => controls::settings(s, t, d, a),
        _ => code(t, d),
    });
    out = out.child(el().w_full().h(1.).fill(t.border)).child(
        t.button("app-runs", "Runs")
            .w_full()
            .h(34.)
            .px(20.)
            .child(symbol(
                if d.show_runs {
                    &glyph::ArrowDown01
                } else {
                    &glyph::ArrowRight01
                },
                12.,
                t.secondary,
            ))
            .child(label("Runs", 12.5, 550., t.secondary))
            .child(label(&a["runCount"].to_string(), 12.5, 400., t.muted))
            .on_press(|s: &mut State| {
                if let Some(d) = &mut s.apps.detail {
                    d.show_runs = !d.show_runs;
                    let id = d.id.clone();
                    s.refresh_runs(&id)
                }
            }),
    );
    if d.show_runs {
        out = out.child(
            col()
                .key("runs-list")
                .w_full()
                .max_h(200.)
                .min_h(46.)
                .pb(10.)
                .shrink()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(if let Some(e) = &d.runs_error {
                    label(e, 13., 400., t.error).px(20.).wrap_anywhere()
                } else if !d.runs_ready {
                    label("Loading runs…", 13., 400., t.muted).px(20.)
                } else if d.runs.is_empty() {
                    label("No runs yet.", 13., 400., t.muted).px(20.)
                } else {
                    col()
                        .w_full()
                        .growth(Default::default())
                        .virtual_rows(
                            d.runs.len(),
                            29.,
                            |s: &State, i| {
                                field(&s.apps.detail.as_ref().unwrap().runs[i], "id")
                                    .to_owned()
                                    .into()
                            },
                            move |s: &State, i| run_row(s, t, i),
                        )
                        .virtual_rows_version(s.apps.version)
                }),
        )
    }
    out
}
fn run_row(s: &State, t: Theme, i: usize) -> El {
    let Some(d) = &s.apps.detail else { return el() };
    let Some(run) = d.runs.get(i) else {
        return el();
    };
    let id = field(run, "id").to_owned();
    let start = run["started"].as_i64().unwrap_or_default();
    let elapsed = duration(run);
    let detail = run["error"].is_string()
        || ["sessions", "calls", "logs"]
            .iter()
            .any(|&key| !list(&run[key]).is_empty());
    let failed = run["status"] == "error";
    let expanded = failed != d.opened.contains(&id);
    let mut out = col().w_full().px(12.).child(
        t.button(&format!("run-summary-{i}"), "Run details")
            .w_full()
            .h(29.)
            .disabled(!detail)
            .child(el().size(6., 6.).radius(3.).fill(if failed {
                t.error
            } else if run["status"] == "ok" {
                t.success
            } else if run["status"] == "running" {
                t.warning
            } else {
                t.muted
            }))
            .child(
                label(&format!("{}()", field(run, "fn")), 12., 500., t.ink)
                    .font(TextStyle::new(12., 500.).mono()),
            )
            .child(label(
                &format!(
                    "{} · {} · {} · {elapsed}",
                    field(run, "status"),
                    field(run, "source"),
                    ago(start)
                ),
                12.,
                400.,
                t.muted,
            ))
            .on_press(move |s: &mut State| {
                if let Some(d) = &mut s.apps.detail {
                    if !d.opened.remove(&id) {
                        d.opened.insert(id.clone());
                    }
                    s.apps.version += 1;
                }
            }),
    );
    if expanded && detail {
        let mut body = col()
            .key("run-detail")
            .w_full()
            .pl(22.)
            .pr(8.)
            .pt(2.)
            .pb(8.)
            .gap(4.);
        for session in list(&run["sessions"]) {
            let url = format!("opencodex://session/{}", field(session, "id"));
            body = body.child(
                t.button(&url, "Open session")
                    .child(label(field(session, "title"), 13., 400., t.accent))
                    .on_press(move |s: &mut State| {
                        s.session_link(&url);
                    }),
            )
        }
        for call in list(&run["calls"]) {
            let source = match field(call, "source") {
                "code" => "set in code",
                "app" => "app model",
                "chat" => "chat’s model",
                "default" => "default model",
                "thread" => "continued thread",
                _ => "",
            };
            let elapsed = if call["ended"].is_null() {
                "running".into()
            } else {
                duration(call)
            };
            body = body.child(
                row()
                    .w_full()
                    .gap(8.)
                    .child(label(
                        &format!("oc.{}", field(call, "kind")),
                        12.,
                        500.,
                        t.ink,
                    ))
                    .child(
                        label(
                            call["model"].as_str().unwrap_or("choosing model…"),
                            12.,
                            400.,
                            t.secondary,
                        )
                        .w(0.)
                        .grow(1.),
                    )
                    .child(label(&format!("{source} · {elapsed}"), 12., 400., t.muted)),
            );
            if let Some(e) = call["error"].as_str() {
                body = body.child(label(e, 12., 400., t.error).wrap_anywhere())
            }
        }
        if let Some(e) = run["error"].as_str() {
            body = body.child(
                label(e, 12., 400., t.error)
                    .wrap_anywhere()
                    .selectable(true),
            )
        }
        if !list(&run["logs"]).is_empty() {
            let logs = list(&run["logs"])
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            body = body.child(
                label(&logs, 11.5, 400., t.secondary)
                    .font(TextStyle::new(11.5, 400.).mono().lh(17.))
                    .w_full()
                    .px(10.)
                    .py(8.)
                    .fill(t.hover)
                    .radius(6.)
                    .wrap_anywhere()
                    .selectable(true),
            )
        }
        out = out.child(body)
    }
    out
}
fn code(t: Theme, d: &Detail) -> El {
    let mut bar = row().h(38.).center_y().px(12.).gap(2.);
    for (i, (name, _)) in d.files.iter().enumerate() {
        bar = bar.child(
            t.button(&format!("app-file-{i}"), name)
                .h(26.)
                .px(10.)
                .role("tab")
                .fill(if d.file == i { t.selected } else { t.surface })
                .child(
                    label(
                        name,
                        12.,
                        400.,
                        if d.file == i { t.ink } else { t.secondary },
                    )
                    .font(TextStyle::new(12., 400.).mono()),
                )
                .on_press(move |s: &mut State| {
                    if let Some(d) = &mut s.apps.detail {
                        d.file = i
                    }
                }),
        )
    }
    let mut out = col()
        .h(0.)
        .grow(1.)
        .w_full()
        .child(
            el().key("app-files")
                .role("tablist")
                .label("Files")
                .w_full()
                .h(38.)
                .scroll_x()
                .child(bar),
        )
        .child(el().h(1.).w_full().fill(t.border));
    if let Some(error) = &d.code_error {
        out = out.child(
            label(error, 13., 400., t.error)
                .key("code-error")
                .wrap_anywhere()
                .padding(12.),
        )
    }
    if let Some((name, code)) = d.files.get(d.file) {
        out = out.child(code.view(t, name))
    } else if d.code_error.is_none() {
        out = out.child(label("Loading code…", 13., 400., t.muted).padding(12.))
    }
    out
}
