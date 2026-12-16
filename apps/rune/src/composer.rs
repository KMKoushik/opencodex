use crate::{State, sidebar::Thread, theme::*};
use rune::{El, GrowthSpec, ScrollSpec, TextEdit, TextStyle, Tx, col, row, text_input};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;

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
struct Choice {
    #[serde(flatten)]
    model: Model,
    name: String,
    enabled: bool,
    #[serde(default)]
    variants: Vec<Variant>,
}
#[derive(Deserialize, Default)]
pub struct Catalog {
    #[serde(skip)]
    directory: String,
    data: Vec<Choice>,
    #[serde(rename = "defaultModel")]
    default: Option<Model>,
    #[serde(skip)]
    error: Option<String>,
}
impl Catalog {
    pub fn valid(&self, dir: Option<&str>) -> bool {
        self.error.is_none() && dir == Some(self.directory.as_str())
    }
}
#[derive(Default)]
struct Draft {
    editor: TextEdit,
    model: Option<Model>,
    revision: u64,
    sending: bool,
    error: Option<String>,
}
#[derive(PartialEq, Copy, Clone)]
enum Menu {
    Model,
    Thinking,
}
#[derive(Default)]
pub struct Drafts {
    pub key: String,
    current: Draft,
    others: HashMap<String, Draft>,
    menu: Option<Menu>,
}
impl Drafts {
    pub fn switch(&mut self, key: String) {
        self.menu = None;
        if self.key == key {
            return;
        }
        let old = std::mem::replace(
            &mut self.current,
            self.others.remove(&key).unwrap_or_default(),
        );
        if old.sending || old.error.is_some() || old.model.is_some() || !old.editor.text.is_empty()
        {
            self.others.insert(self.key.clone(), old);
        }
        self.key = key;
    }
    fn get_mut(&mut self, key: &str) -> &mut Draft {
        if self.key == key {
            &mut self.current
        } else {
            self.others.entry(key.into()).or_default()
        }
    }
}
impl State {
    pub fn starter(&mut self, text: &str, tx: &mut Tx) {
        let d = &mut self.drafts.current;
        d.editor = TextEdit::new(text);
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
                let mut catalog: Catalog = api.get("/models", &[("directory", &dir)])?;
                catalog.directory = dir;
                catalog.data.retain(|v| v.enabled);
                Ok(catalog)
            },
            move |s, result| {
                if s.generation != generation {
                    return;
                }
                match result {
                    Ok(catalog) => s.chat.catalog = catalog,
                    Err(e) => s.chat.catalog.error = Some(e),
                }
            },
        )
    }
    fn model(&self) -> Option<&Model> {
        self.drafts
            .current
            .model
            .as_ref()
            .or(self.chat.model.as_ref())
            .or(self.chat.catalog.default.as_ref())
    }
    fn choice(&self) -> Option<&Choice> {
        let model = self.model()?;
        self.chat
            .catalog
            .data
            .iter()
            .find(|c| c.model.id == model.id && c.model.provider == model.provider)
    }
    fn pick(&mut self, model: Model) {
        self.drafts.current.model = Some(model);
        self.drafts.current.revision += 1;
        self.drafts.menu = None;
    }
    fn submit(&mut self, tx: &mut Tx) {
        if tx.key_repeat()
            || self.drafts.current.sending
            || self.drafts.current.editor.text.trim().is_empty()
        {
            return;
        }
        self.drafts.menu = None;
        self.drafts.current.sending = true;
        self.drafts.current.error = None;
        let key = self.drafts.key.clone();
        if let Some(thread) = &self.thread {
            tx.scroll_to_bottom(format!("timeline-{}", thread.id));
            self.prompt(key);
            return;
        }
        let project = self.project;
        let mut input = json!({"directory":self.directory()});
        if let Some(model) = self.model() {
            input["model"] = json!(model)
        }
        // Preserve the captured revision even while session creation is in flight.
        let capture = self.capture();
        self.request(
            move |api| api.post("/sessions", input),
            move |s, res| match res.and_then(thread_info) {
                Err(error) => {
                    let draft = s.drafts.get_mut(&key);
                    draft.sending = false;
                    draft.error = Some(error);
                }
                Ok(thread) => {
                    let id = thread.id.clone();
                    s.sidebar.upsert(project, thread.clone());
                    if s.drafts.key == key {
                        s.drafts.key = id.clone();
                        s.open(project, thread)
                    } else if let Some(draft) = s.drafts.others.remove(&key) {
                        s.drafts.others.insert(id.clone(), draft);
                    }
                    s.admit(id, capture);
                }
            },
        );
    }
    fn capture(&self) -> (u64, Value) {
        let mut input = json!({"text":self.drafts.current.editor.text});
        if let Some(model) = &self.drafts.current.model {
            input["model"] = json!(model)
        }
        (self.drafts.current.revision, input)
    }
    fn prompt(&mut self, key: String) {
        self.admit(key, self.capture())
    }
    fn admit(&mut self, id: String, (revision, input): (u64, Value)) {
        let path = format!("/sessions/{id}/prompt");
        self.request(
            move |api| api.post(&path, input),
            move |s, result| {
                let draft = s.drafts.get_mut(&id);
                draft.sending = false;
                match result {
                    Err(e) => draft.error = Some(e),
                    Ok(_) if revision == draft.revision => {
                        draft.editor = TextEdit::default();
                        draft.model = None;
                        draft.revision += 1;
                    }
                    _ => {}
                }
                if s.drafts.key == id {
                    s.refresh()
                }
            },
        );
    }
    fn stop(&mut self) {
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
    Ok(Thread {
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
fn options(s: &State, t: Theme, menu: Menu) -> El {
    let count = match menu {
        Menu::Model => s.chat.catalog.data.len(),
        Menu::Thinking => 1 + s.choice().map_or(0, |c| c.variants.len()),
    };
    let rows = col()
        .w_full()
        .key("choices")
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            30.,
            |_: &State, i| format!("option-{i}").into(),
            move |s: &State, i| {
                let (name, model) = match menu {
                    Menu::Model => {
                        let c = &s.chat.catalog.data[i];
                        (
                            format!("{}   ·   {}", c.name, c.model.provider),
                            c.model.clone(),
                        )
                    }
                    Menu::Thinking => {
                        let Some(c) = s.choice() else { return col() };
                        let mut m = c.model.clone();
                        m.variant = if i == 0 {
                            None
                        } else {
                            Some(c.variants[i - 1].id.clone())
                        };
                        (m.variant.clone().unwrap_or("Default".into()), m)
                    }
                };
                t.button(&format!("pick-{i}"), &name)
                    .w_full()
                    .child(label(&name, 13., 450., t.ink))
                    .on_press(move |s: &mut State| s.pick(model.clone()))
            },
        );
    col()
        .key("picker")
        .w_full()
        .h((count.min(7) as f32) * 30. + 12.)
        .padding(6.)
        .fill(t.elevated)
        .border(1., t.border)
        .radius(12.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(rows)
}
pub fn view(s: &State, t: Theme, width: f32) -> El {
    let d = &s.drafts.current;
    let mut outer = col().key("composer").w(width).gap(8.).pt(6.);
    if let Some(e) = &s.chat.catalog.error {
        outer = outer.child(
            t.button("reload-models", "Retry models")
                .child(label(&format!("Retry models · {e}"), 12., 500., t.error))
                .on_press(State::load_models),
        )
    }
    if let Some(error) = &d.error {
        outer = outer.child(label(error, 13., 450., t.error).wrap())
    }
    if let Some(menu) = s.drafts.menu {
        outer = outer.child(options(s, t, menu))
    }
    let editor = text_input(&d.editor, TextStyle::new(14., 400.).lh(22.))
        .key(format!("draft-{}", s.drafts.key))
        .label("Prompt")
        .placeholder("Ask anything", t.muted)
        .color(t.ink)
        .w_full()
        .min_h(46.)
        .wrap()
        .on_edit(|s: &mut State| &mut s.drafts.current.editor)
        .on_input_change(|s: &mut State, tx| {
            s.drafts.current.revision += 1;
            tx.follow_edge()
        })
        .on_submit(State::submit);
    let mut toolbar = row().w_full().center_y().gap(4.);
    for (key, menu, name) in [
        (
            "models",
            Menu::Model,
            s.choice().map(|c| c.name.as_str()).unwrap_or("Model"),
        ),
        (
            "thinking",
            Menu::Thinking,
            s.model()
                .and_then(|m| m.variant.as_deref())
                .unwrap_or("Default"),
        ),
    ] {
        if menu == Menu::Thinking && s.choice().is_none_or(|c| c.variants.is_empty()) {
            continue;
        }
        toolbar = toolbar.child(
            t.button(key, name)
                .shrink()
                .min_w(0.)
                .child(label(name, 13., 500., t.secondary))
                .child(label("⌄", 12., 500., t.muted))
                .on_press(move |s: &mut State| {
                    s.drafts.menu = if s.drafts.menu == Some(menu) {
                        None
                    } else {
                        Some(menu)
                    }
                }),
        );
    }
    toolbar = toolbar.child(spacer());
    if s.chat.active {
        toolbar = toolbar.child(label("Working…", 12., 450., t.muted)).child(
            t.button("stop", "Stop")
                .center()
                .radius(16.)
                .fill(t.ink)
                .child(label("■", 13., 500., t.surface))
                .on_press(State::stop),
        );
    }
    if !s.chat.active || !d.editor.text.is_empty() {
        let enabled = !d.sending && !d.editor.text.trim().is_empty();
        toolbar = toolbar.child(
            t.button("send", "Send")
                .w(30.)
                .px(0.)
                .center()
                .radius(15.)
                .fill(if enabled { t.ink } else { t.selected })
                .child(label(
                    if d.sending { "…" } else { "↑" },
                    19.,
                    550.,
                    if enabled { t.surface } else { t.muted },
                ))
                .on_press(State::submit),
        );
    }
    outer.child(
        col()
            .w_full()
            .fill(t.elevated)
            .border(1., t.border)
            .radius(18.)
            .padding(11.)
            .child(
                col()
                    .key("input-scroll")
                    .w_full()
                    .max_h(160.)
                    .px(5.)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(editor),
            )
            .child(toolbar),
    )
}
