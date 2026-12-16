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
    pub fn poll_stream(&mut self, tx: &mut Tx) {
        if let Some(due) = self.chat.due {
            let wait = due.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                tx.wake_after(wait);
                return;
            }
            self.chat.due = None;
            self.refresh();
            if self.stream.offline {
                self.chat.due = Some(Instant::now() + Duration::from_secs(3));
                tx.wake_after(Duration::from_secs(3));
            }
        }
    }
    fn event(&mut self, event: Event) {
        if affects_sidebar(&event.kind) {
            self.sidebar_due()
        }
        let d = event.data;
        let child = d.session.is_some() && d.session.as_deref() == self.children.id();
        if affects_sidebar(&event.kind) || child && !event.kind.ends_with(".delta") {
            self.children.invalidate(d.session.as_deref())
        }
        if let Some(id) = d.session.as_deref()
            && let Some((n, title)) = alert(&event.kind)
        {
            self.notify_event(id, n, title);
        }
        if !child && d.session.as_deref() != Some(self.drafts.key.as_str()) {
            return;
        }
        match event.kind.as_str() {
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
            "session.metadata.updated" => {
                self.refresh_sides();
                self.invalidate();
            }
            "session.step.started" => {
                self.chat.clear_overlay();
                self.invalidate()
            }
            "session.execution.started" => {
                self.chat.active = true;
                self.invalidate()
            }
            ty if ty.starts_with("permission.") => self.load_permissions(),
            ty if ty.starts_with("form.") => self.load_forms(),
            ty if ty.starts_with("session.inbox.") => {
                self.load_inbox();
                self.invalidate()
            }
            "session.execution.succeeded"
            | "session.execution.failed"
            | "session.step.ended"
            | "session.renamed"
            | "session.model.selected" => self.invalidate(),
            ty if ty.starts_with("session.tool.") && !ty.ends_with(".delta") => self.invalidate(),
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
                    s.load_models();
                    s.load_permissions();
                    s.load_inbox();
                    s.refresh_threads();
                    s.tasks_changed();
                    s.refresh_sides();
                    s.sync_canvas(None, "reconnect");
                    s.refresh_apps();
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
                    if matches!(kind, "source" | "app" | "list") {
                        s.refresh_apps()
                    }
                    if let Some(id) = event["id"].as_str() {
                        if kind == "app" {
                            s.refresh_runs(id)
                        } else {
                            s.sync_canvas(Some(id), kind)
                        }
                    }
                })
            }
            "opencode" => {
                let Ok(mut event) = serde_json::from_str::<Event>(body) else {
                    continue;
                };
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
                if matches!(event.kind.as_str(), "model.updated" | "provider.updated") {
                    if tx.send(Box::new(State::load_models)).is_err() {
                        return false;
                    }
                    wake();
                    continue;
                }
                if !affects_sidebar(&event.kind) {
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
