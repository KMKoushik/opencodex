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
    selected: Arc<RwLock<String>>,
    pub offline: bool,
}
#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
    data: Data,
}
#[derive(Deserialize)]
struct Data {
    #[serde(rename = "sessionID")]
    session: Option<String>,
    #[serde(rename = "assistantMessageID")]
    message: Option<String>,
    ordinal: Option<usize>,
    delta: Option<serde_json::Value>,
}
impl State {
    pub fn listen(&mut self) {
        let url = format!("{}/api/events", self.api.as_ref().unwrap().origin);
        let selected = self.stream.selected.clone();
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
                    if !read(reader, &selected, &tx, &wake) {
                        return;
                    }
                }
                if tx
                    .send(Box::new(|s| {
                        s.stream.offline = true;
                        s.chat.clear_overlay();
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
        *self.stream.selected.write().unwrap() = self.drafts.key.clone();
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
        let d = event.data;
        if d.session.as_deref() != Some(self.drafts.key.as_str()) {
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
                self.chat
                    .part(format!("{msg}:{kind}:{n}"), kind == "reasoning", delta);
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
    selected: &RwLock<String>,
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
                }
                s.invalidate()
            }),
            "unavailable" => return true,
            "opencode" => {
                let Ok(event) = serde_json::from_str::<Event>(body) else {
                    continue;
                };
                if matches!(event.kind.as_str(), "model.updated" | "provider.updated") {
                    if tx.send(Box::new(State::load_models)).is_err() {
                        return false;
                    }
                    wake();
                    continue;
                }
                if event.data.session.as_deref() != Some(selected.read().unwrap().as_str()) {
                    continue;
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
