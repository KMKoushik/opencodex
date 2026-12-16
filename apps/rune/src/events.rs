use crate::{State, Update};
use rune::{Tx, Waker};
use serde::Deserialize;
use std::{
    io::{BufRead, BufReader, Read},
    sync::{Arc, RwLock, mpsc::SyncSender},
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Stream {
    selected: Arc<RwLock<(String, Option<String>)>>,
    pub files: Arc<crate::workbench::FileEvents>,
    pub offline: bool,
    canvas: Changes,
}
#[derive(Default)]
struct Changes {
    due: Option<Instant>,
    catalog: bool,
    list: bool,
    runs: bool,
    source: bool,
    data: bool,
    tasks: bool,
}
#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
    location: Option<Location>,
    data: Data,
}
#[derive(Deserialize)]
struct Location {
    directory: Option<String>,
}
#[derive(Deserialize)]
struct Data {
    #[serde(rename = "projectID")]
    project: Option<String>,
    idle: Option<i64>,
    error: Option<serde_json::Value>,
    metadata: Option<serde_json::Value>,
    cost: Option<f64>,
    tokens: Option<serde_json::Value>,
    file: Option<String>,
    form: Option<Form>,
    #[serde(rename = "sessionID")]
    session: Option<String>,
    #[serde(rename = "assistantMessageID")]
    message: Option<String>,
    ordinal: Option<usize>,
    delta: Option<serde_json::Value>,
}
#[derive(Deserialize)]
struct Form {
    #[serde(rename = "sessionID")]
    session: String,
}
fn affects_sidebar(kind: &str) -> bool {
    kind.starts_with("session.execution.")
        || kind.starts_with("permission.")
        || kind.starts_with("form.")
        || matches!(
            kind,
            "session.created" | "session.renamed" | "session.deleted"
        )
}
fn alert(kind: &str) -> Option<(usize, &'static str)> {
    match kind {
        "session.execution.succeeded" => Some((0, "Reply finished")),
        "session.execution.failed" => Some((0, "Reply failed")),
        "permission.asked" => Some((2, "Permission needed")),
        "form.created" => Some((1, "Question waiting")),
        _ => None,
    }
}
impl State {
    pub fn notifications(&mut self) {
        if !rune_notify::available() {
            return;
        }
        let (sender, wake) = (self.tx.clone(), self.wake.clone());
        rune_notify::on_click(move |click| {
            if let Some(id) = click.get("session") {
                let url = format!("opencodex://session/{id}");
                let _ = sender.try_send(Box::new(move |s| {
                    s.session_link(&url);
                    rune_notify::bring_to_front()
                }));
                wake()
            }
        });
    }
    fn notify_event(&mut self, id: &str, n: usize, title: &'static str) {
        if !self.prefs.notifications[n]
            || self.headless
            || !rune_notify::available()
            || rune_notify::app_focused()
        {
            return;
        }
        let id = id.to_owned();
        self.request(
            move |api| {
                let mut v: serde_json::Value = api.get(&format!("/sessions/{id}"), &[])?;
                if n == 0 && v["parentID"].is_string() {
                    return Ok(None);
                }
                for _ in 0..8 {
                    let Some(parent) = v["parentID"]
                        .as_str()
                        .or(v["metadata"]["opencodexSideChat"]["parentID"].as_str())
                    else {
                        break;
                    };
                    v = api.get(&format!("/sessions/{parent}"), &[])?
                }
                if v["metadata"]["opencodexMuted"] == true
                    || n == 0 && v["metadata"]["opencodexApp"].is_object()
                {
                    return Ok(None);
                }
                Ok(Some((
                    v["id"].as_str().ok_or("Missing ID")?.to_owned(),
                    v["title"].as_str().unwrap_or("OpenCodex").to_owned(),
                )))
            },
            move |s, r| {
                if let Ok(Some((id, body))) = r
                    && s.prefs.notifications[n]
                    && !rune_notify::app_focused()
                {
                    rune_notify::post(
                        &rune_notify::Notification::new(&id, title)
                            .group("opencodex-chats")
                            .body(body)
                            .info("session", &id),
                    );
                }
            },
        )
    }
    pub fn listen(&mut self) {
        let url = format!("{}/api/events", self.api.as_ref().unwrap().origin);
        let selected = self.stream.selected.clone();
        let files = self.stream.files.clone();
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .timeout_connect(Some(Duration::from_secs(5)))
                .timeout_per_read(Some(Duration::from_secs(45)))
                .build()
                .into();
            loop {
                if let Ok(response) = agent.get(&url).call() {
                    let reader = BufReader::new(response.into_body().into_reader());
                    if !read(reader, &selected, &files, &tx, &wake) {
                        return;
                    }
                }
                if tx
                    .send(Box::new(|s| {
                        s.stream.offline = true;
                        s.chat.clear_overlay();
                        s.children.clear_overlay();
                        s.invalidate()
                    }))
                    .is_err()
                {
                    return;
                }
                wake();
                std::thread::sleep(Duration::from_secs(3));
            }
        });
    }
    pub fn select_stream(&self) {
        *self.stream.selected.write().unwrap() = (
            self.drafts.key.clone(),
            self.children.id().map(str::to_owned),
        );
    }
    fn invalidate(&mut self) {
        self.chat
            .due
            .get_or_insert_with(|| Instant::now() + Duration::from_millis(120));
    }
    pub fn poll_stream(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        if let Some(due) = self.stream.canvas.due {
            let wait = due.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                let changes = std::mem::take(&mut self.stream.canvas);
                let cards_changed = self.refresh_cards();
                if changes.catalog {
                    self.refresh_apps()
                }
                if changes.runs || changes.source {
                    self.refresh_app_detail(changes.runs, changes.source)
                }
                if changes.source || changes.list {
                    self.refresh_canvas_panel(changes.list, changes.source)
                }
                self.sync_canvas(changes.source, changes.data, changes.tasks);
                changed = self.headless || cards_changed;
            } else {
                tx.wake_after(wait)
            }
        }
        if let Some(due) = self.chat.due {
            let wait = due.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                tx.wake_after(wait);
                return changed;
            }
            self.chat.due = None;
            self.refresh();
            changed |= self.headless;
            if self.stream.offline {
                self.chat.due = Some(Instant::now() + Duration::from_secs(3));
                tx.wake_after(Duration::from_secs(3));
            }
        }
        changed
    }
    pub fn canvas_changed(&mut self, kind: &str, id: Option<&str>) {
        if matches!(kind, "source" | "list" | "reconnect") {
            self.cards.invalidate(id);
        }
        // Only the foreground app, canvas and code view hold live snapshots.
        // A burst needs one refresh of each, regardless of the number of files.
        let selected = id.is_none_or(|id| {
            self.apps.showing(id) || self.showing_canvas(id) || self.panel.showing_source(id)
        });
        let c = &mut self.stream.canvas;
        match kind {
            "source" => {
                c.catalog = true;
                c.source |= selected
            }
            "data" if selected => c.data = true,
            "app" => {
                c.catalog = true;
                c.runs |= selected
            }
            "list" => {
                c.catalog = true;
                c.list = true
            }
            "tasks" => c.tasks = true,
            "reconnect" => {
                c.catalog = true;
                c.list = true;
                c.runs = true;
                c.source = true;
                c.data = true;
                c.tasks = true
            }
            _ => return,
        }
        c.due
            .get_or_insert_with(|| Instant::now() + Duration::from_millis(100));
    }
    fn event(&mut self, event: Event) {
        let d = event.data;
        let id = d.session.as_deref();
        let ty = event.kind.as_str();
        let child = id.is_some() && id == self.children.id();
        let selected = id == Some(self.drafts.key.as_str());
        if let Some(id) = id {
            match ty {
                "session.viewed" | "session.metadata.updated" => {
                    let metadata = d.metadata.as_ref().filter(|m| m.is_object());
                    self.session_markers(id, metadata, d.idle);
                    if selected && let Some(m) = metadata {
                        self.sides_changed(m)
                    }
                    if selected || child {
                        let info = if child {
                            &mut self.children.chat.info
                        } else {
                            &mut self.chat.info
                        };
                        if info["id"] == id {
                            if let Some(m) = d.metadata {
                                info["metadata"] = m
                            }
                            if let Some(idle) = d.idle
                                && idle > info["time"]["viewed"].as_i64().unwrap_or_default()
                            {
                                info["time"]["viewed"] = idle.into()
                            }
                        }
                    }
                    return;
                }
                "session.usage.updated" => {
                    if let Some(cost) = d.cost {
                        self.details.update_cost(id, cost);
                        if selected || child {
                            let info = if child {
                                &mut self.children.chat.info
                            } else {
                                &mut self.chat.info
                            };
                            if info["id"] == id {
                                info["cost"] = cost.into();
                                if let Some(tokens) = d.tokens {
                                    info["tokens"] = tokens
                                }
                            }
                        }
                    }
                    return;
                }
                _ => {}
            }
        }
        if affects_sidebar(&event.kind) {
            if (ty.starts_with("permission.") || ty.starts_with("form."))
                && let Some(id) = id
            {
                self.chat.activity.request_changed(id)
            }
            self.sidebar_due()
        }
        if affects_sidebar(&event.kind)
            || child && !ty.ends_with(".delta") && ty != "session.tool.progress"
        {
            self.children.invalidate(d.session.as_deref())
        }
        if let Some(id) = d.session.as_deref()
            && let Some((n, title)) = alert(&event.kind)
        {
            self.notify_event(id, n, title);
        }
        if !child && !selected {
            return;
        }
        if ty.starts_with("session.execution.") {
            let c = if child {
                &mut self.children.chat
            } else {
                &mut self.chat
            };
            c.active = ty == "session.execution.started";
            c.execution_error = if ty == "session.execution.failed" {
                d.error
                    .as_ref()
                    .and_then(|e| e["message"].as_str().or_else(|| e.as_str()))
                    .filter(|e| !e.is_empty())
                    .map(str::to_owned)
            } else {
                None
            };
            if !child {
                self.invalidate()
            }
            return;
        }
        match ty {
            ty @ ("session.reasoning.started"
            | "session.reasoning.delta"
            | "session.text.started"
            | "session.text.delta") => {
                let (Some(msg), Some(n)) = (d.message, d.ordinal) else {
                    return;
                };
                let kind = if ty.starts_with("session.text.") {
                    "text"
                } else {
                    "reasoning"
                };
                let delta = if ty.ends_with(".delta") {
                    let Some(v) = d.delta.as_ref().and_then(|v| v.as_str()) else {
                        return;
                    };
                    Some(v)
                } else {
                    None
                };
                let key = format!("{msg}:{kind}:{n}");
                if child {
                    self.children.part(key, kind == "reasoning", delta)
                } else {
                    self.chat.part(key, kind == "reasoning", delta)
                }
            }
            ty if child => {
                if ty == "session.step.started" {
                    self.children.clear_overlay()
                }
            }
            "session.step.started" => {
                self.chat.clear_overlay();
                self.invalidate()
            }
            ty if ty.starts_with("permission.") => self.load_permissions(),
            ty if ty.starts_with("form.") => self.load_forms(),
            ty if ty.starts_with("session.inbox.") => {
                self.load_inbox();
                self.invalidate()
            }
            "session.step.ended"
            | "session.step.failed"
            | "session.retry.scheduled"
            | "session.permissions"
            | "session.agent.selected"
            | "session.renamed"
            | "session.model.selected" => self.invalidate(),
            ty if (ty.starts_with("session.tool.") || ty.starts_with("session.compaction."))
                && !ty.ends_with(".delta")
                && ty != "session.tool.progress" =>
            {
                self.invalidate()
            }
            _ => {}
        }
    }
}

// Hono sends one JSON data line per event. Ignore keepalives and retry fields.
fn read(
    mut input: impl BufRead,
    selected: &RwLock<(String, Option<String>)>,
    files: &crate::workbench::FileEvents,
    tx: &SyncSender<Update>,
    wake: &Waker,
) -> bool {
    let mut line = String::new();
    let mut name = String::new();
    loop {
        line.clear();
        match input.by_ref().take(8 * 1024 * 1024).read_line(&mut line) {
            Ok(0) | Err(_) => return true,
            _ if !line.ends_with('\n') => return true,
            _ => {}
        }
        if let Some(value) = line.strip_prefix("event:") {
            name = value.trim().to_string();
            continue;
        }
        let Some(body) = line.strip_prefix("data:") else {
            continue;
        };
        let change: Update = match name.as_str() {
            "ready" => Box::new(|s| {
                if s.stream.offline {
                    s.stream.offline = false;
                    s.chat.clear_overlay();
                    s.chat.execution_error = None;
                    s.children.chat.execution_error = None;
                    s.load_forms();
                    s.reset_commands();
                    s.checkout_changed(None);
                    if s.panel.details() {
                        s.load_details()
                    }
                    s.terminals_changed(None);
                    s.shells_changed(None);
                    s.chat.activity.reconnect();
                    s.load_models();
                    s.load_permissions();
                    s.load_inbox();
                    s.sidebar.recheck_pins = true;
                    s.refresh_projects();
                    s.refresh_threads();
                    s.tasks_changed();
                    s.refresh_sides();
                    s.canvas_changed("reconnect", None);
                    s.children.invalidate(None);
                    s.stream.files.changed(None, None);
                }
                s.invalidate()
            }),
            "unavailable" => return true,
            "canvas" => {
                let Ok(event) = serde_json::from_str::<serde_json::Value>(body) else {
                    continue;
                };
                Box::new(move |s| {
                    let kind = event["type"].as_str().unwrap_or_default();
                    if kind == "tasks" {
                        s.tasks_changed()
                    }
                    s.canvas_changed(kind, event["id"].as_str())
                })
            }
            "opencode" => {
                let Ok(mut event) = serde_json::from_str::<Event>(body) else {
                    continue;
                };
                if event.kind == "project.updated" {
                    if tx.send(Box::new(State::refresh_projects)).is_err() {
                        return false;
                    }
                    wake();
                    continue;
                }
                if event.kind.starts_with("rpc.opencodex.tasks.") {
                    if tx.send(Box::new(State::tasks_changed)).is_err() {
                        return false;
                    }
                    wake();
                    continue;
                }
                if matches!(
                    event.kind.as_str(),
                    "filesystem.changed" | "vcs.branch.updated"
                ) {
                    if files.changed(
                        event.location.as_ref().and_then(|l| l.directory.as_deref()),
                        event.data.file.as_deref(),
                    ) {
                        wake()
                    }
                    continue;
                }
                if event.data.session.is_none()
                    && let Some(form) = event.data.form.take()
                {
                    event.data.session = Some(form.session)
                }
                let ty = event.kind.as_str();
                let models = ty == "models-dev.refreshed"
                    || matches!(
                        ty.split_once('.').map(|(prefix, _)| prefix),
                        Some("model" | "provider" | "credential" | "config" | "agent")
                    );
                let workspace = matches!(
                    ty,
                    "mcp.status.changed" | "skill.updated" | "config.updated"
                );
                let tree = matches!(ty, "worktree.updated" | "worktree.resolved");
                let pty = ty.starts_with("pty.");
                let shell = matches!(ty, "shell.created" | "shell.exited" | "shell.deleted");
                if models || workspace || tree || pty || shell {
                    let reset = matches!(ty, "skill.updated" | "config.updated");
                    let dir = event.location.and_then(|v| v.directory);
                    if tx
                        .send(Box::new(move |s| {
                            if models {
                                s.load_models()
                            }
                            if shell {
                                s.shells_changed(dir.as_deref())
                            }
                            if tree {
                                s.checkout_changed(event.data.project.as_deref())
                            }
                            if pty {
                                s.terminals_changed(dir.as_deref())
                            }
                            if workspace && (dir.is_none() || dir.as_deref() == s.directory()) {
                                if reset {
                                    s.reset_commands()
                                }
                                s.reload_details()
                            }
                        }))
                        .is_err()
                    {
                        return false;
                    }
                    wake();
                    continue;
                }
                if !affects_sidebar(&event.kind)
                    && !matches!(
                        ty,
                        "session.metadata.updated" | "session.viewed" | "session.usage.updated"
                    )
                {
                    let selected = selected.read().unwrap();
                    let id = event.data.session.as_ref();
                    if id != Some(&selected.0) && (id.is_none() || id != selected.1.as_ref()) {
                        continue;
                    }
                }
                Box::new(move |s| s.event(event))
            }
            _ => continue,
        };
        if tx.send(change).is_err() {
            return false;
        }
        wake()
    }
}
