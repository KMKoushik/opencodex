use crate::{State, sidebar::Thread, theme::*};
use rune::{El, ScrollSpec, TextEdit, TextStyle, Tx, col, row, text_input};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
mod attachments;
pub mod checkout;
pub(crate) mod context;
pub mod fork;
mod models;
pub mod review;
mod rewind;
mod side;
use side::Pane;
pub use side::side_view;
mod storage;
pub(crate) mod suggest;
use attachments::Attachment;
pub use storage::{Persistence, Preferences};
use suggest::Suggestions;
struct Capture {
    revision: u64,
    input: Value,
    files: Vec<Attachment>,
    command_directory: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Model {
    pub id: String,
    #[serde(rename = "providerID")]
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}
#[derive(Deserialize)]
struct Variant {
    id: String,
}
#[derive(Deserialize)]
struct Agent {
    id: String,
    name: String,
    description: Option<String>,
}
#[derive(Deserialize)]
struct Choice {
    #[serde(flatten)]
    model: Model,
    name: String,
    enabled: bool,
    #[serde(skip)]
    search: String,
    #[serde(default)]
    limit: Value,
    #[serde(default)]
    variants: Vec<Variant>,
}
#[derive(Deserialize, Default)]
pub struct Catalog {
    #[serde(default)]
    agents: Vec<Agent>,
    #[serde(default)]
    providers: Vec<Provider>,
    #[serde(skip)]
    directory: String,
    data: Vec<Choice>,
    #[serde(rename = "defaultModel")]
    default: Option<Model>,
    #[serde(skip)]
    error: Option<String>,
}
#[derive(Deserialize)]
struct Provider {
    id: String,
    name: String,
    canonical: Option<String>,
}
impl Catalog {
    pub fn display(&self, model: &Model) -> String {
        let name = self
            .data
            .iter()
            .find(|entry| entry.model.id == model.id && entry.model.provider == model.provider)
            .map_or(&model.id, |c| &c.name);
        model.variant.as_ref().map_or_else(
            || name.clone(),
            |variant| format!("{name} · {}", title(variant)),
        )
    }
    pub fn capacity(&self, m: &Model) -> Option<u64> {
        self.data
            .iter()
            .find(|c| c.model.id == m.id && c.model.provider == m.provider)?
            .limit["context"]
            .as_u64()
            .filter(|n| *n > 0)
    }
    pub fn valid(&self, dir: Option<&str>) -> bool {
        self.error.is_none() && dir == Some(self.directory.as_str())
    }
}
#[derive(Default)]
struct Draft {
    attachment_error: Option<String>,
    agent: Option<String>,
    checkout: Option<checkout::Choice>,
    comments: Vec<review::Comment>,
    reading: bool,
    files: Vec<Attachment>,
    mentions: Vec<suggest::Mention>,
    mention_ranges: Vec<(usize, usize)>,
    full: bool,
    editor: TextEdit,
    model: Option<Model>,
    revision: u64,
    sending: bool,
    error: Option<String>,
}
impl Draft {
    fn send_failed(&mut self, message: String, pane: Pane) {
        self.error = Some(if pane == Pane::Side {
            message
        } else {
            format!("{message} Your draft is kept. Check the conversation before sending again.")
        });
    }
}
#[derive(PartialEq, Copy, Clone)]
enum Menu {
    Agent,
    Model,
    Thinking,
    Access,
}
#[derive(Default)]
pub struct Drafts {
    fork: Option<fork::Picker>,
    drop_target: Option<Pane>,
    picker: Pane,
    pub checkout: checkout::Checkout,
    review: Option<review::Review>,
    review_group: Option<review::Group>,
    project_models: Vec<(String, Model)>,
    variants: Vec<Model>,
    suggestions: Suggestions,
    pub lookup: rune::Latest<crate::Update>,
    pub thumbs: rune::Latest<crate::Update>,
    pub side_thumbs: rune::Latest<crate::Update>,
    models: models::Picker,
    usage: models::Usage,
    agent_index: usize,
    changing: Option<String>,
    access_request: Option<(String, String)>,
    access_error: Option<String>,
    pub key: String,
    current: Draft,
    others: HashMap<String, Draft>,
    menu: Option<Menu>,
}
impl Drafts {
    pub fn project_model(&self, directory: &str) -> Option<&Model> {
        self.project_models
            .iter()
            .rev()
            .find(|(dir, _)| dir == directory)
            .map(|(_, m)| m)
    }
    pub fn sending(&self) -> bool {
        self.current.sending
    }
    pub fn access_busy(&self, id: &str) -> bool {
        self.changing.as_deref() == Some(id)
    }
    pub fn switch(&mut self, key: String) {
        self.fork = None;
        self.drop_target = None;
        self.picker = Pane::Main;
        self.checkout = Default::default();
        self.lookup.cancel();
        self.suggestions = Default::default();
        self.changing = None;
        self.access_request = None;
        self.access_error = None;
        self.menu = None;
        self.review = None;
        self.review_group = None;
        if self.key == key {
            return;
        }
        let old = std::mem::replace(
            &mut self.current,
            self.others.remove(&key).unwrap_or_default(),
        );
        if old.sending
            || old.agent.is_some()
            || old.checkout.is_some()
            || old.reading
            || old.full
            || !old.files.is_empty()
            || !old.comments.is_empty()
            || old.error.is_some()
            || old.model.is_some()
            || !old.editor.text.is_empty()
        {
            self.others.insert(self.key.clone(), old);
        }
        self.key = key;
    }
    // A deleted side chat may still have pending file or prompt callbacks.
    // Only explicit draft creation can put it back in the store.
    fn existing(&mut self, key: &str) -> Option<&mut Draft> {
        if self.key == key {
            Some(&mut self.current)
        } else {
            self.others.get_mut(key)
        }
    }
}
impl State {
    pub fn starter(&mut self, text: &str, tx: &mut Tx) {
        let d = &mut self.drafts.current;
        d.editor = TextEdit::new(text);
        d.refresh_mentions();
        d.revision += 1;
        tx.focus_when_shown(format!("draft-{}", self.drafts.key), false);
    }
    pub fn directory(&self) -> Option<&str> {
        self.thread
            .as_ref()
            .map(|v| v.directory.as_str())
            .or_else(|| {
                self.sidebar
                    .projects
                    .get(self.project)
                    .map(|p| p.canonical.as_str())
            })
    }
    pub fn load_models(&mut self) {
        let Some(dir) = self.directory().map(str::to_owned) else {
            return;
        };
        let generation = self.generation;
        self.latest(
            |s| &s.models,
            move |api| {
                let mut catalog: Catalog =
                    api.get("/models", &[("directory", &dir), ("agents", "1")])?;
                catalog.directory = dir;
                catalog.prepare();
                Ok(catalog)
            },
            move |s, result| {
                if s.generation != generation {
                    return;
                }
                match result {
                    Ok(catalog) => {
                        s.chat.catalog = catalog;
                        if s.drafts.menu == Some(Menu::Model) {
                            s.filter_models(None)
                        }
                    }
                    Err(e) => s.chat.catalog.error = Some(e),
                }
            },
        )
    }
    fn agent(&self) -> &str {
        self.drafts
            .current
            .agent
            .as_deref()
            .or_else(|| self.chat.info["agent"].as_str())
            .unwrap_or("build")
    }
    fn open_agents(&mut self) {
        self.drafts.picker = Pane::Main;
        let agents = &self.chat.catalog.agents;
        if agents.is_empty() {
            self.drafts.current.error =
                Some("The connected gateway did not return any primary agents.".into());
            return;
        }
        self.drafts.agent_index = agents
            .iter()
            .position(|a| a.id == self.agent())
            .unwrap_or(0);
        self.drafts.menu = Some(Menu::Agent)
    }
    fn pick_agent(&mut self, i: usize, tx: &mut Tx) {
        if let Some(a) = self.chat.catalog.agents.get(i) {
            self.drafts.current.agent = Some(a.id.clone());
            self.drafts.current.revision += 1;
            self.drafts.current.error = None;
            self.drafts.menu = None;
            tx.focus_when_shown(format!("draft-{}", self.drafts.key), false)
        }
    }
    fn model(&self) -> Option<&Model> {
        Pane::Main.model(self)
    }
    fn choice(&self) -> Option<&Choice> {
        self.drafts.picker.choice(self)
    }
    fn remember_variant(&mut self, model: &Model) {
        self.drafts
            .variants
            .retain(|m| m.id != model.id || m.provider != model.provider);
        self.drafts.variants.push(model.clone());
        if self.drafts.variants.len() > 64 {
            self.drafts.variants.remove(0);
        }
    }
    fn pick(&mut self, mut model: Model) {
        let previous = self.drafts.picker.model(self).cloned();
        if previous
            .as_ref()
            .is_none_or(|m| m.id != model.id || m.provider != model.provider)
        {
            if let Some(previous) = previous {
                self.remember_variant(&previous);
            }
            if model.variant.is_none()
                && let Some(saved) = self
                    .drafts
                    .variants
                    .iter()
                    .find(|m| m.id == model.id && m.provider == model.provider)
                    .and_then(|m| m.variant.as_ref())
                && self.chat.catalog.data.iter().any(|c| {
                    c.model.id == model.id
                        && c.model.provider == model.provider
                        && c.variants.iter().any(|v| v.id == *saved)
                })
            {
                model.variant = Some(saved.clone())
            }
        }
        self.remember_variant(&model);
        if let Some(dir) = self.directory().map(str::to_string) {
            self.drafts.project_models.retain(|(d, _)| d != &dir);
            self.drafts.project_models.push((dir, model.clone()));
            if self.drafts.project_models.len() > 64 {
                self.drafts.project_models.remove(0);
            }
        }
        let d = self.drafts.picker.edit(self);
        d.model = Some(model);
        d.revision += 1;
        self.drafts.menu = None;
    }
    pub fn confirming_access(&self) -> bool {
        self.drafts.menu == Some(Menu::Access)
            && self
                .drafts
                .access_request
                .as_ref()
                .is_none_or(|(session, id)| {
                    if *session == self.drafts.key {
                        self.chat.can_grant(id)
                    } else {
                        self.children.id() == Some(session.as_str())
                            && self.children.chat.can_grant(id)
                    }
                })
    }
    pub fn request_access(&mut self, session: String, id: String, tx: &mut Tx) {
        if self.drafts.changing.is_some() {
            return;
        }
        self.confirm_access(tx);
        self.drafts.access_request = Some((session, id))
    }
    pub fn dismiss_access(&mut self) {
        if self.drafts.changing.is_none() {
            self.drafts.menu = None;
            self.drafts.access_request = None;
            self.drafts.access_error = None;
        }
    }
    pub fn sync_access(&mut self) {
        if self.drafts.menu == Some(Menu::Access) && !self.confirming_access() {
            self.drafts.menu = None;
            self.drafts.access_request = None;
            self.drafts.access_error = None;
        }
    }
    pub fn confirm_access(&mut self, tx: &mut Tx) {
        if self.drafts.changing.is_some() {
            return;
        }
        self.drafts.access_request = None;
        self.drafts.access_error = None;
        self.drafts.picker = Pane::Main;
        self.drafts.menu = Some(Menu::Access);
        tx.focus_when_shown("cancel-access", false)
    }
    pub fn full(&self) -> bool {
        if self.thread.is_none() {
            return self.drafts.current.full;
        }
        self.chat.info["permissions"]
            .as_array()
            .and_then(|v| v.last())
            .is_some_and(|rule| {
                rule["action"] == "*" && rule["resource"] == "*" && rule["effect"] == "allow"
            })
    }
    fn change_access(&mut self, full: bool) {
        if self.drafts.changing.is_some() || full && !self.confirming_access() {
            return;
        }
        if self.thread.is_none() {
            self.drafts.current.full = full;
            self.dismiss_access();
            return;
        }
        let session = self
            .drafts
            .access_request
            .as_ref()
            .filter(|_| full)
            .map_or_else(|| self.drafts.key.clone(), |v| v.0.clone());
        let path = format!("/sessions/{session}/access");
        let generation = self.generation;
        self.drafts.changing = Some(session.clone());
        self.drafts.access_error = None;
        self.request(
            move |api| api.post(&path, json!({"mode":if full{"full"}else{"default"}})),
            move |s, r| {
                if generation != s.generation {
                    return;
                }
                s.drafts.changing = None;
                s.sidebar_due();
                if full && s.confirming_access() {
                    match r {
                        Ok(_) => s.dismiss_access(),
                        Err(e) => s.drafts.access_error = Some(e),
                    }
                } else if !full && let Err(e) = r {
                    s.drafts.current.error = Some(e)
                }
                if s.drafts.key == session {
                    s.refresh();
                    s.load_permissions()
                } else {
                    s.child_requests_changed(&session)
                }
            },
        )
    }
    pub fn composer_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        if self.drafts.menu == Some(Menu::Agent) && self.board.title.is_none() {
            let count = self.chat.catalog.agents.len().max(1);
            let i = self.drafts.agent_index.min(count - 1);
            match e.key {
                rune::Key::Escape => self.drafts.menu = None,
                rune::Key::Enter => self.pick_agent(i, tx),
                rune::Key::Up | rune::Key::Down => {
                    self.drafts.agent_index = if e.key == rune::Key::Up {
                        (i + count - 1) % count
                    } else {
                        (i + 1) % count
                    };
                    tx.scroll_into_view(format!("agent-{}", self.drafts.agent_index))
                }
                _ => return false,
            }
            return true;
        }
        if self.checkout_key(e, tx) {
            return true;
        }
        if self.review_key(e, tx) {
            return true;
        }
        if self.answering() {
            return false;
        }
        if self.child_reader
            || self.drafts.checkout.removed
            || self.board.title.is_some()
            || self.directory().is_none()
            || self.finding()
            || self.panel.active()
                && tx.focused() != Some(format!("draft-{}", self.drafts.key).as_str())
        {
            return false;
        }
        match &e.key {
            rune::Key::Escape if self.drafts.menu.is_some() || self.suggesting() => {
                self.drafts.menu = None;
                self.drafts.suggestions.hide()
            }
            _ if self.drafts.menu == Some(Menu::Access) => return false,
            rune::Key::Enter if e.mods.cmd => self.submit(tx),
            rune::Key::Text(value)
                if !tx.text_focused() && !e.mods.cmd && !e.mods.ctrl && !value.is_empty() =>
            {
                self.drafts.current.editor.insert(value);
                self.input_changed(Pane::Main, tx);
                tx.focus_when_shown(format!("draft-{}", self.drafts.key), false)
            }
            _ => return false,
        }
        true
    }
    fn submit(&mut self, tx: &mut Tx) {
        if tx.key_repeat()
            || (self.thread.is_some() && self.chat.info["id"] != self.drafts.key)
            || self.drafts.fork.is_some()
            || self.drafts.checkout.removed
            || self.drafts.current.sending
            || self.drafts.access_busy(&self.drafts.key)
            || self.drafts.current.reading
            || self.drafts.menu == Some(Menu::Access)
            || (self.drafts.current.editor.text.trim().is_empty()
                && self.drafts.current.files.is_empty()
                && self.drafts.current.comments.is_empty())
        {
            return;
        }
        self.drafts.menu = None;
        if self.local_command(tx) {
            return;
        }
        if self.agent() != "build"
            && !self
                .chat
                .catalog
                .agents
                .iter()
                .any(|a| a.id == self.agent())
        {
            self.drafts.current.error = Some(format!(
                "{} is unavailable. Select an available primary agent before sending.",
                self.agent()
            ));
            return;
        }
        self.drafts.suggestions.hide();
        let Some(mut capture) = self.capture(Pane::Main) else {
            return;
        };
        self.drafts.current.sending = true;
        self.drafts.current.error = None;
        let key = self.drafts.key.clone();
        if let Some(thread) = &self.thread {
            tx.scroll_to_bottom_instant(format!("timeline-{}", thread.id));
            self.start_prompt(key, capture);
            return;
        }
        let project = self.project;
        let mut input = json!({"directory":self.directory()});
        if let Some(model) = self.model() {
            input["model"] = json!(model)
        }
        // Preserve the captured revision even while session creation is in flight.
        let full = self.drafts.current.full;
        self.request(
            move |api| {
                capture.resolve(api)?;
                let session = api.post("/sessions", input)?;
                if full {
                    let id = session["id"].as_str().ok_or("Missing session ID")?;
                    api.post(&format!("/sessions/{id}/access"), json!({"mode":"full"}))?;
                }
                Ok((thread_info(session)?, capture))
            },
            move |s, res| match res {
                Err(error) => {
                    if let Some(draft) = s.drafts.existing(&key) {
                        draft.sending = false;
                        draft.send_failed(error, Pane::Main);
                    }
                }
                Ok((thread, capture)) => {
                    let id = thread.id.clone();
                    if s.sidebar.projects[project].id.is_empty() {
                        s.refresh_projects()
                    }
                    s.sidebar.upsert(project, thread.clone());
                    if s.drafts.key == key {
                        s.drafts.key = id.clone();
                        s.open(project, thread)
                    } else if let Some(draft) = s.drafts.others.remove(&key) {
                        s.drafts.others.insert(id.clone(), draft);
                    }
                    s.start_prompt(id, capture);
                }
            },
        );
    }
    fn capture(&mut self, pane: Pane) -> Option<Capture> {
        let mut input = self.prompt_body(pane);
        if input["text"].as_str().is_some_and(|text| {
            text.len() > 200_000 && text.encode_utf16().take(200_001).count() > 200_000
        }) {
            pane.edit(self).send_failed(
                "The draft is too long. Shorten it before sending.".into(),
                pane,
            );
            return None;
        }
        if pane == Pane::Main && self.agent() != "build" {
            input["agent"] = json!(self.agent())
        }
        let draft = pane.draft(self);
        if let Some(model) = pane.model(self) {
            input["model"] = json!(model)
        }
        Some(Capture {
            revision: draft.revision,
            command_directory: input["command"]
                .as_str()
                .map(|_| self.directory().unwrap_or_default().to_owned()),
            input,
            files: draft.files.clone(),
        })
    }
    fn admit(&mut self, id: String, mut capture: Capture) {
        let revision = capture.revision;
        let pane = if self.children.id() == Some(&id) {
            Pane::Side
        } else {
            Pane::Main
        };
        let path = format!("/sessions/{id}/prompt");
        self.request(
            move |api| {
                capture.resolve(api)?;
                let Capture {
                    mut input, files, ..
                } = capture;
                if !files.is_empty() {
                    input["files"] = Value::Array(files.iter().map(Attachment::payload).collect())
                }
                api.post(&path, input)
            },
            move |s, result| {
                let accepted = result.is_ok();
                s.store.dirty = true;
                let Some(draft) = s.drafts.existing(&id) else {
                    return;
                };
                draft.sending = false;
                match result {
                    Err(e) => draft.send_failed(e, pane),
                    Ok(_) if revision == draft.revision => {
                        draft.attachment_error = None;
                        draft.editor = TextEdit::default();
                        draft.model = None;
                        draft.agent = None;
                        draft.files.clear();
                        draft.comments.clear();
                        draft.mentions.clear();
                        draft.mention_ranges.clear();
                        draft.full = false;
                        draft.checkout = None;
                        draft.revision += 1;
                    }
                    _ => {}
                }
                if s.drafts.key == id {
                    if accepted {
                        if s.drafts.current.comments.is_empty() {
                            s.drafts.review_group = None;
                        }
                        s.sync_annotations();
                        s.background_work();
                        s.load_inbox();
                    }
                    s.refresh()
                } else if s.panel.side_active() && s.children.id() == Some(&id) {
                    s.load_children(false)
                }
            },
        );
    }
    pub fn choose_prompt(&mut self, action: &str, tx: &mut Tx) {
        self.drafts.picker = Pane::Main;
        match action {
            "composer.focus" => tx.focus_when_shown(format!("draft-{}", self.drafts.key), false),
            "model.choose" => self.open_models(tx),
            "thinking.choose" if self.model().is_some() => self.open_thinking(tx),
            "thinking.cycle"
                if let Some(mut model) = self.model().cloned()
                    && let Some(c) = self.choice() =>
            {
                let index = c
                    .variants
                    .iter()
                    .position(|v| Some(&v.id) == model.variant.as_ref())
                    .map_or(0, |i| i + 1);
                model.variant = c.variants.get(index).map(|v| v.id.clone());
                self.pick(model)
            }
            _ => {}
        }
    }
    pub fn stop(&mut self) {
        if !self.chat.active || self.chat.stopping {
            return;
        }
        let path = format!("/sessions/{}/interrupt", self.drafts.key);
        let generation = self.generation;
        self.chat.stopping = true;
        self.request(
            move |api| api.post(&path, json!({})),
            move |s, result| {
                if generation != s.generation {
                    return;
                }
                s.chat.stopping = false;
                if let Err(e) = result {
                    s.drafts.current.error = Some(e)
                }
                s.refresh()
            },
        )
    }
}
pub fn thread_info(v: Value) -> crate::Result<Thread> {
    thread_summary(&v)
}
pub fn thread_summary(v: &Value) -> crate::Result<Thread> {
    Ok(Thread {
        project_id: v["projectID"].as_str().unwrap_or_default().into(),
        time: serde_json::from_value(v["time"].clone()).unwrap_or_default(),
        fork: v.get("fork").filter(|v| v.is_object()).cloned(),
        pinned: v["metadata"]["opencodexPinned"].as_f64(),
        done: v["metadata"]["opencodexDone"].as_f64(),
        muted: v["metadata"]["opencodexMuted"] == true,
        unread: v["metadata"]["opencodexUnread"].as_str().map(str::to_owned),
        id: v["id"].as_str().ok_or("Missing session ID")?.into(),
        title: v["title"].as_str().unwrap_or("New thread").into(),
        directory: v["location"]["directory"]
            .as_str()
            .ok_or("Missing directory")?
            .into(),
        updated: v["time"]["updated"].as_i64().unwrap_or(0),
    })
}
pub fn provider_icon(id: &str) -> &'static rune::Icon {
    glyph::provider(match id {
        "codex" | "chatgpt" => "openai",
        "claude" | "claude-code" | "claude-agent" => "anthropic",
        "gemini" | "google-vertex" => "google",
        "copilot" | "github-copilot-enterprise" => "github-copilot",
        "ollama-cloud" => "ollama",
        "azure-cognitive-services" => "azure",
        _ => id,
    })
}
pub(crate) fn title(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}
pub fn access_dialog(s: &State, t: Theme, height: f32) -> El {
    col()
        .absolute(0., 0.)
        .w_full()
        .h_full()
        .center()
        .child(
            rune::el()
                .absolute(0., 0.)
                .w_full()
                .h_full()
                .fill(rune::Color::srgb(0).alpha(0.48))
                .on_press(State::dismiss_access),
        )
        .child(
            options(s, t, Menu::Access, 440.)
                .max_w(440.)
                .max_h((height - 32.).max(120.))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .shadow(7., 20., t.shadow),
        )
}
fn options(s: &State, t: Theme, menu: Menu, width: f32) -> El {
    if menu == Menu::Agent {
        let n = s.chat.catalog.agents.len();
        return col()
            .key("agent-list")
            .w(width.min(318.))
            .h(12. + 50. * n.min(6) as f32)
            .padding(6.)
            .radius(12.)
            .fill(t.elevated)
            .border(1., t.border)
            .shadow(5., 18., t.shadow)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(col().w_full().growth(Default::default()).virtual_rows(
                n,
                50.,
                |_: &State, i| format!("agent-{i}").into(),
                move |s: &State, i| {
                    let a = &s.chat.catalog.agents[i];
                    let mut info = col().w(0.).grow(1.).gap(3.).child(label(
                        &title(&a.name),
                        13.,
                        500.,
                        t.ink,
                    ));
                    if let Some(note) = &a.description {
                        info = info.child(label(note, 11., 400., t.muted))
                    }
                    let mut b = t
                        .button(&format!("agent-{i}"), &a.name)
                        .w_full()
                        .h(50.)
                        .child(symbol(&glyph::Bot, 16., t.secondary))
                        .child(info);
                    if i == s.drafts.agent_index {
                        b = b.fill(t.hover)
                    }
                    if s.agent() == a.id {
                        b = b.child(symbol(&glyph::Tick02, 14., t.ink))
                    }
                    b.on_press(move |s: &mut State, tx: &mut Tx| s.pick_agent(i, tx))
                },
            ))
            .anchored_fit("agents", rune::Side::Top, rune::Align::End, 6.);
    }
    if menu == Menu::Access {
        let busy = s.drafts.changing.is_some();
        let mut dialog=col().key("confirm-access").role("dialog").label("Enable full access?")
            .modal(true,State::dismiss_access).w_full().padding(21.).fill(t.elevated).radius(14.).border(1.,t.border)
            .child(row().w_full().center_y().h(28.).child(label("Enable full access?",16.,600.,t.ink)).child(spacer())
                .child(t.icon("close-access","Close",&glyph::Cancel01).disabled(busy).on_press(State::dismiss_access)))
            .child(rune::el().h(20.))
            .child(rune::text("This agent can read and change files outside the project and run commands without approval, including destructive commands and access to secrets. Only enable this for work you trust.\nApplies to this thread and new subagents. Existing subagents keep their own permissions. Pending approvals in this thread will be allowed. Your global OpenCode settings stay unchanged; server policies still apply.").font(TextStyle::new(12.,400.).lh(18.)).color(t.muted).w_full().wrap());
        if let Some(err) = &s.drafts.access_error {
            dialog = dialog.child(
                rune::text(err.clone())
                    .font(TextStyle::new(14., 400.).lh(21.))
                    .color(t.error)
                    .pb(16.)
                    .key("access-error")
                    .role("alert")
                    .w_full()
                    .wrap_anywhere(),
            )
        }
        return dialog.child(
            row()
                .key("access-actions")
                .w_full()
                .gap(8.)
                .child(spacer())
                .child(
                    t.ceramic(t.button("cancel-access", "Cancel"))
                        .disabled(busy)
                        .h(32.)
                        .px(14.)
                        .child(label("Cancel", 13., 500., t.ink))
                        .on_press(State::dismiss_access),
                )
                .child(
                    t.primary(t.button("allow-full", "Enable full access"))
                        .disabled(busy)
                        .h(32.)
                        .px(14.)
                        .child(label(
                            if busy {
                                "Enabling…"
                            } else {
                                "Enable full access"
                            },
                            13.,
                            600.,
                            t.surface,
                        ))
                        .on_press(|s: &mut State| s.change_access(true)),
                ),
        );
    }
    models::view(s, t, menu)
}
pub fn view(s: &State, t: Theme, width: f32) -> El {
    compose(s, t, width, Pane::Main)
}
fn compose(s: &State, t: Theme, width: f32, pane: Pane) -> El {
    let side = pane == Pane::Side;
    let d = pane.draft(s);
    let submit = move |s: &mut State, tx: &mut Tx| {
        if side {
            s.submit_side(tx)
        } else {
            s.submit(tx)
        }
    };
    let mut outer = col()
        .key(if side { "side-composer" } else { "composer" })
        .on_focus_within_change(move |s: &mut State, within, _| {
            if !within && s.drafts.suggestions.pane == pane {
                s.drafts.suggestions.hide()
            }
        })
        .w(width)
        .gap(8.)
        .pt(6.);
    if let Some(e) = &s.chat.catalog.error {
        outer = outer.child(
            t.button("reload-models", "Retry models")
                .child(label(&format!("Retry models · {e}"), 12., 500., t.error))
                .on_press(State::load_models),
        )
    }
    if let Some(error) = &d.error {
        let message = if side {
            format!("{error} Your draft is kept.")
        } else {
            error.clone()
        };
        outer = outer.child(
            label(&message, 12., 400., t.error)
                .key("prompt-error")
                .role("alert")
                .min_h(18.)
                .w_full()
                .wrap(),
        )
    }
    if d.reading {
        outer = outer.child(label("Reading files…", 12., 400., t.muted).key("reading-files"))
    }
    let editor = text_input(
        &d.editor,
        TextStyle::new(s.font_size(), 400.).lh(s.font_size() * 1.5),
    )
    .key(format!("draft-{}", pane.key(s)))
    .label(if side { "Side question" } else { "Prompt" })
    .decorations(suggest::marks(&d.mention_ranges, t))
    .placeholder(
        if side {
            "Ask a side question"
        } else {
            "Ask anything, or describe what to build"
        },
        t.muted,
    )
    .color(t.ink)
    .w_full()
    .min_h(52.)
    .wrap()
    .on_edit(move |s: &mut State| &mut pane.edit(s).editor)
    .on_input_change(move |s: &mut State, tx| s.input_changed(pane, tx))
    .on_input_selection(move |s: &mut State, tx| {
        if tx.text_focused()
            && (pane == Pane::Main || s.panel.side_active() && s.children.id().is_some())
        {
            s.suggest_at_caret(pane, tx)
        }
    })
    .on_input_paste(move |s: &mut State, content, tx| s.paste_prompt(pane, content, tx))
    .on_input_key(move |s: &mut State, e, tx| {
        s.drafts.suggestions.pane == pane && s.suggest_key(e, tx)
    })
    .on_drop_files(move |s: &mut State, files, tx| s.attach(pane, files, tx))
    .on_submit(submit);
    let narrow = width <= 504.;
    let mut toolbar = row().w_full().center_y().gap(4.).child(
        t.icon(
            if side { "side-attach" } else { "attach" },
            "Attach files",
            &glyph::PlusSign,
        )
        .size(30., 30.)
        .on_press(move |s: &mut State, tx: &mut Tx| s.choose_files(pane, tx)),
    );
    let mut bottom = if narrow {
        Some(std::mem::replace(
            &mut toolbar,
            row().w_full().gap(4.).center_y(),
        ))
    } else {
        toolbar = toolbar.child(spacer());
        None
    };
    if !side
        && (s.chat.catalog.agents.len() > 1
            || s.agent() != "build"
            || s.drafts.menu == Some(Menu::Agent))
    {
        let name = s
            .chat
            .catalog
            .agents
            .iter()
            .find(|a| a.id == s.agent())
            .map_or(s.agent(), |a| &a.name);
        let mut b = t
            .button("agents", "Choose agent")
            .help(format!("Agent: {name}"))
            .gap(5.)
            .px(6.)
            .child(symbol(&glyph::Bot, 15., t.secondary));
        if width >= 530. {
            b = b
                .child(label(&title(name), 12.5, 500., t.secondary).max_w(100.))
                .child(symbol(&glyph::ArrowDown01, 12., t.muted))
        }
        let agent = b.on_press(|s: &mut State| {
            s.drafts.suggestions.hide();
            if s.drafts.menu == Some(Menu::Agent) {
                s.drafts.menu = None
            } else {
                s.open_agents()
            }
        });
        if let Some(row) = bottom.take() {
            bottom = Some(row.child(agent))
        } else {
            toolbar = toolbar.child(agent)
        }
    }
    if s.thread.is_some() {
        toolbar = toolbar.child(context::button(s, t, pane))
    }
    for (key, menu, name) in [
        (
            "models",
            Menu::Model,
            pane.choice(s).map(|c| c.name.as_str()).unwrap_or("Model"),
        ),
        (
            "thinking",
            Menu::Thinking,
            pane.model(s)
                .and_then(|m| m.variant.as_deref())
                .unwrap_or("Default"),
        ),
    ] {
        if menu == Menu::Thinking && pane.choice(s).is_none_or(|c| c.variants.is_empty()) {
            continue;
        }
        let key = if side {
            format!("side-{key}")
        } else {
            key.to_string()
        };
        let expanded = s.drafts.picker == pane && s.drafts.menu == Some(menu);
        let b = t.button(&key, name).expanded(expanded).min_w(0.);
        let mut b = if narrow && menu == Menu::Thinking {
            b.max_w((width * 0.36).min(240.))
        } else {
            b.shrink().max_w(240.)
        };
        if menu == Menu::Model
            && let Some(m) = pane.model(s)
        {
            b = t
                .ceramic(b)
                .child(symbol(s.chat.catalog.logo(&m.provider), 18., t.ink))
        }
        toolbar = toolbar.child(
            b.child(label(
                &title(name),
                12.5,
                500.,
                if menu == Menu::Model {
                    t.ink
                } else {
                    t.secondary
                },
            ))
            .child(symbol(
                if expanded {
                    &glyph::ArrowUp01
                } else {
                    &glyph::ArrowDown01
                },
                14.,
                t.muted,
            ))
            .on_key_preview(move |s: &mut State, event, tx| {
                if !matches!(event.key, rune::Key::Up | rune::Key::Down) {
                    return false;
                }
                s.drafts.picker = pane;
                s.drafts.suggestions.hide();
                if menu == Menu::Model {
                    s.open_models(tx)
                } else {
                    s.open_thinking(tx)
                }
                true
            })
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.drafts.suggestions.hide();
                if s.drafts.picker != pane {
                    s.drafts.menu = None
                }
                s.drafts.picker = pane;
                if s.drafts.menu == Some(menu) {
                    s.drafts.menu = None
                } else if menu == Menu::Model {
                    s.open_models(tx)
                } else {
                    s.open_thinking(tx)
                }
            }),
        );
    }
    let top = bottom.map(|b| std::mem::replace(&mut toolbar, b));
    let mut actions = row().gap(8.).center_y();
    if !side {
        let full = s.full();
        let name = if full { "Full access" } else { "Permissions" };
        let mut permission = t.button("access", name).gap(6.).child(symbol(
            if full {
                &glyph::ShieldEnergy
            } else {
                &glyph::Shield01
            },
            16.,
            if full { t.error } else { t.secondary },
        ));
        if width >= 470. {
            permission = permission.child(label(
                name,
                12.5,
                500.,
                if full { t.error } else { t.secondary },
            ))
        }
        let access = permission
            .disabled(s.drafts.access_busy(&s.drafts.key))
            .px(if width >= 470. { 8. } else { 7. })
            .on_press(|s: &mut State, tx: &mut Tx| {
                if s.full() {
                    s.change_access(false)
                } else {
                    s.confirm_access(tx)
                }
            });
        if narrow {
            toolbar = toolbar.child(access)
        } else {
            actions = actions.child(access)
        }
    }
    if narrow {
        toolbar = toolbar.child(spacer())
    }
    let chat = pane.chat(s);
    if chat.active {
        actions = actions.child(
            t.ceramic(t.button(if side { "side-stop" } else { "stop" }, "Stop"))
                .disabled(chat.stopping)
                .size(34., 34.)
                .px(0.)
                .center()
                .radius(12.)
                .child(symbol(&glyph::Stop, 16., t.ink))
                .on_press(move |s: &mut State| if side { s.stop_side() } else { s.stop() }),
        );
    }
    let enabled = !s.drafts.checkout.removed
        && (s.thread.is_none() || chat.info["id"] == pane.key(s))
        && (side || !s.drafts.access_busy(&s.drafts.key))
        && !d.sending
        && !d.reading
        && (!d.editor.text.trim().is_empty() || !d.files.is_empty() || !d.comments.is_empty());
    let send = t
        .button(if side { "side-send" } else { "send" }, "Send message")
        .disabled(!enabled)
        .size(34., 34.)
        .px(0.)
        .center()
        .radius(12.)
        .child(symbol(
            if d.sending {
                &glyph::MoreHorizontal
            } else {
                &glyph::ArrowUp02
            },
            16.,
            if enabled { t.surface } else { t.muted },
        ))
        .on_press(submit);
    toolbar = toolbar.child(actions.pl(if narrow { 0. } else { 4. }).child(if enabled {
        t.primary(send)
    } else {
        t.ceramic(send)
    }));
    let mut card = col()
        .key("prompt-card")
        .w_full()
        .on_drop_hover_within(move |s: &mut State, over, _| {
            if over {
                s.drafts.drop_target = Some(pane)
            } else if s.drafts.drop_target == Some(pane) {
                s.drafts.drop_target = None
            }
        })
        .on_drop_files(move |s: &mut State, files, tx| s.attach(pane, files, tx))
        .gradient(t.elevated, t.surface)
        .shadow(6., 20., t.shadow)
        .border_gradient(1., t.border, t.hover)
        .focus_within_ring(1., 0., t.ink.alpha(if t.dark { 0.09 } else { 0.31 }))
        .radius(18.)
        .padding(10.)
        .pl(14.)
        .pt(14.)
        .gap(8.);
    if !d.files.is_empty() {
        card = card.child(attachments::chips(d, t, pane))
    }
    if let Some(error) = &d.attachment_error {
        card = card.child(
            label(error, 12., 400., t.error)
                .key("attachment-error")
                .role("alert")
                .w_full()
                .min_h(18.)
                .px(4.)
                .wrap(),
        )
    }
    if !d.comments.is_empty() {
        outer = outer.child(review::chips(s, t))
    }
    card = card.child(
        col()
            .key(if side {
                "side-input-scroll"
            } else {
                "input-scroll"
            })
            .w_full()
            .max_h(240.)
            .px(2.)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(editor),
    );
    let toolbar = toolbar.key("prompt-toolbar");
    card = card.child(if let Some(top) = top {
        col()
            .key("prompt-controls")
            .w_full()
            .gap(4.)
            .child(top.key("prompt-options"))
            .child(toolbar)
    } else {
        toolbar
    });
    if s.drafts.drop_target == Some(pane) {
        let stroke = if s.prefs.themes[t.dark as usize] == 0
            && s.prefs.colors[t.dark as usize][0].is_none()
        {
            t.ink
        } else {
            t.accent
        };
        card = card.child(
            row()
                .absolute(0., 0.)
                .key("drop-overlay")
                .w_full()
                .h_full()
                .center()
                .fill(t.elevated)
                .radius(18.)
                .border(1., stroke)
                .child(label("Drop files to attach", 14., 400., stroke))
                .inert(),
        )
    }
    outer = outer.child(card);
    if s.drafts.checkout.removed {
        return outer.inert().child(
            label(
                "This worktree was removed. The conversation is read-only.",
                12.5,
                400.,
                t.muted,
            )
            .w(width)
            .pl(12.)
            .wrap(),
        );
    }
    if !side && let Some(bar) = checkout::bar(s, t, width) {
        outer = outer.child(bar)
    }
    if s.drafts.picker == pane
        && let Some(menu @ (Menu::Thinking | Menu::Model | Menu::Agent)) = s.drafts.menu
    {
        outer = outer.child(options(s, t, menu, width))
    } else if s.drafts.suggestions.pane == pane && s.suggesting() {
        outer = outer.child(suggest::view(s, t, width))
    } else if s.thread.is_some() && pane.chat(s).indicator.open() {
        outer = outer.child(context::popover(s, t, pane))
    }
    outer
}
