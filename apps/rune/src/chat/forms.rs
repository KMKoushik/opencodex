use super::*;
use rune::{Key, TextEdit, Tx, text_input};
use serde_json::json;

pub(super) struct Form {
    id: String,
    title: String,
    fields: Vec<Field>,
    page: usize,
    review: bool,
    collapsed: bool,
    count: usize,
    sending: bool,
    error: Option<String>,
}
struct Field {
    key: String,
    kind: String,
    spec: Value,
    value: Value,
    options: Vec<Value>,
    custom: bool,
    input: TextEdit,
}
impl Field {
    fn new(mut spec: Value) -> Result<Self> {
        let key = spec["key"].as_str().ok_or("Missing question key")?.into();
        let kind = spec["type"]
            .as_str()
            .ok_or("Missing question type")?
            .to_owned();
        let value = spec.get_mut("default").map(Value::take).unwrap_or_default();
        let options = if kind == "boolean" {
            vec![
                json!({"label":"Yes","value":true}),
                json!({"label":"No","value":false}),
            ]
        } else {
            spec["options"].as_array().cloned().unwrap_or_default()
        };
        let custom = !value.is_null()
            && spec["custom"] == true
            && !options.iter().any(|o| o["value"] == value);
        let initial = match &value {
            Value::Array(items) => items
                .iter()
                .filter_map(Value::as_str)
                .filter(|v| !options.iter().any(|o| o["value"] == *v))
                .collect::<Vec<_>>()
                .join("\n"),
            Value::String(v) if custom || options.is_empty() => v.clone(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        };
        Ok(Self {
            key,
            kind,
            spec,
            value,
            options,
            custom,
            input: TextEdit::new(initial),
        })
    }
    fn name(&self) -> &str {
        self.spec["title"].as_str().unwrap_or(&self.key)
    }
    fn selected(&self, v: &Value) -> bool {
        self.value
            .as_array()
            .map_or(self.value == *v, |a| a.contains(v))
    }
    fn choose(&mut self, i: usize) {
        let Some(option) = self.options.get(i) else {
            if self.spec["custom"] == true {
                self.custom = !self.custom;
                self.update()
            }
            return;
        };
        let v = option["value"].clone();
        if self.kind == "multiselect" {
            if !self.value.is_array() {
                self.value = json!([])
            }
            let items = self.value.as_array_mut().unwrap();
            if items.contains(&v) {
                items.retain(|q| q != &v)
            } else {
                items.push(v)
            }
        } else {
            self.custom = false;
            self.value = v
        }
    }
    fn update(&mut self) {
        let text = &self.input.text;
        self.value = match &*self.kind {
            "number" | "integer" => {
                if text.trim().is_empty() {
                    Value::Null
                } else {
                    text.trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|v| v.is_finite())
                        .map_or_else(|| json!(text), |v| json!(v))
                }
            }
            "multiselect" => {
                let mut items: Vec<_> = self
                    .options
                    .iter()
                    .filter(|o| self.selected(&o["value"]))
                    .map(|o| o["value"].clone())
                    .collect();
                if self.options.is_empty() || self.custom {
                    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
                        if !items.contains(&json!(line)) {
                            items.push(json!(line))
                        }
                    }
                }
                Value::Array(items)
            }
            _ => {
                if self.options.is_empty() || self.custom {
                    json!(text)
                } else {
                    Value::Null
                }
            }
        }
    }
    fn validate(&self) -> Option<&'static str> {
        let v = &self.value;
        if self.kind == "external" || self.spec["hidden"] == true {
            return None;
        }
        if v.is_null()
            || v.as_str().is_some_and(|v| v.trim().is_empty())
            || v.as_array().is_some_and(Vec::is_empty)
        {
            return (self.spec["required"] == true)
                .then_some("Choose or enter an answer to continue.");
        }
        if matches!(self.kind.as_str(), "integer" | "number") {
            let Some(n) = v.as_f64() else {
                return Some("Enter a number.");
            };
            if self.kind == "integer" && n.fract() != 0. {
                return Some("Enter a whole number.");
            }
            if self.spec["minimum"].as_f64().is_some_and(|m| n < m)
                || self.spec["maximum"].as_f64().is_some_and(|m| n > m)
            {
                return Some("Enter a number within the allowed range.");
            }
        }
        let (n, min, max) = if let Some(a) = v.as_array() {
            (a.len(), "minItems", "maxItems")
        } else {
            (
                v.as_str().unwrap_or_default().encode_utf16().count(),
                "minLength",
                "maxLength",
            )
        };
        if self.spec[min].as_u64().is_some_and(|m| (n as u64) < m) {
            return Some("The answer is too short.");
        }
        if self.spec[max].as_u64().is_some_and(|m| n as u64 > m) {
            return Some("The answer is too long.");
        }
        None
    }
}
impl Form {
    pub(super) fn new(v: Value, count: usize) -> Result<Self> {
        Ok(Self {
            id: v["id"].as_str().ok_or("Missing form ID")?.into(),
            title: v["title"].as_str().unwrap_or("Questions").into(),
            fields: v["fields"]
                .as_array()
                .ok_or("Missing questions")?
                .iter()
                .cloned()
                .map(Field::new)
                .collect::<Result<_>>()?,
            page: 0,
            review: false,
            collapsed: false,
            count,
            sending: false,
            error: None,
        })
    }
    fn applies(&self, f: &Field) -> bool {
        f.spec["when"].as_array().into_iter().flatten().all(|c| {
            let equal = self
                .fields
                .iter()
                .any(|q| q.key == c["key"] && q.value == c["value"]);
            equal == (c["op"] == "eq")
        })
    }
    fn pages(&self) -> Vec<usize> {
        self.fields
            .iter()
            .enumerate()
            .filter_map(|(i, q)| (q.spec["hidden"] != true && self.applies(q)).then_some(i))
            .collect()
    }
    fn view_field(&self, i: usize, t: Theme, scope: Scope) -> El {
        let f = &self.fields[i];
        let multi = f.kind == "multiselect";
        let mut out = col().w_full().gap(3.).child(
            text(
                f.spec["description"]
                    .as_str()
                    .or(f.spec["title"].as_str())
                    .unwrap_or(&self.title)
                    .to_owned(),
            )
            .font(TextStyle::new(14., 600.).lh(20.))
            .color(t.ink)
            .wrap()
            .w_full()
            .px(8.)
            .pb(10.),
        );
        if f.kind == "external" {
            if let Some(url) = f.spec["url"]
                .as_str()
                .filter(|v| v.starts_with("https://") || v.starts_with("http://"))
            {
                let url = url.to_owned();
                return out.child(
                    t.button("external", "Open link")
                        .child(label("Open link ↗", 13., 500., t.ink))
                        .on_press(move |s: &mut State, tx: &mut Tx| timeline::link(s, &url, tx)),
                );
            }
            return out.child(label("Invalid external URL", 13., 400., t.error));
        }
        if !f.options.is_empty() {
            out = out.child(
                label(
                    if multi {
                        "Select one or more answers"
                    } else {
                        "Select one answer"
                    },
                    12.,
                    400.,
                    t.muted,
                )
                .px(8.)
                .pb(6.),
            )
        }
        for n in 0..f.options.len() + usize::from(f.spec["custom"] == true) {
            let o = f.options.get(n);
            let checked = o.map_or(f.custom, |v| f.selected(&v["value"]));
            let name = o
                .and_then(|v| v["label"].as_str().or(v["value"].as_str()))
                .unwrap_or("Type your own answer");
            let mut icon = row()
                .size(15., 15.)
                .radius(if multi { 4. } else { 8. })
                .border(1., t.secondary)
                .center();
            if checked {
                icon = icon
                    .fill(t.ink)
                    .child(symbol(&glyph::Tick02, 12., t.surface))
            }
            let mut copy = col()
                .grow(1.)
                .w(0.)
                .gap(4.)
                .child(label(name, 13., 500., t.ink));
            let description = o.and_then(|v| v["description"].as_str());
            if let Some(desc) = description {
                copy = copy.child(
                    text(desc.to_owned())
                        .font(TextStyle::new(12., 400.).lh(17.))
                        .color(t.muted)
                        .w_full()
                        .wrap(),
                )
            }
            let button = t
                .button(&format!("option-{i}-{n}"), name)
                .h(if description.is_some() { 58. } else { 40. })
                .w_full()
                .gap(10.)
                .child(icon)
                .child(copy)
                .child(label(&(n + 1).to_string(), 11., 400., t.muted))
                .on_press(move |s: &mut State, tx: &mut Tx| s.choose_answer(scope, i, n, tx));
            out = out.child(if checked {
                button.fill(t.selected)
            } else {
                button
            })
        }
        if f.options.is_empty() || f.custom {
            out = out.child(
                text_input(&f.input, TextStyle::new(14., 400.).lh(22.))
                    .key(format!("answer-{i}"))
                    .label(f.name().to_owned())
                    .placeholder(
                        if multi {
                            "One answer per line"
                        } else {
                            "Type your answer"
                        },
                        t.muted,
                    )
                    .color(t.ink)
                    .w_full()
                    .min_h(42.)
                    .padding(10.)
                    .wrap()
                    .radius(9.)
                    .border(1., t.border)
                    .on_edit(move |s: &mut State| {
                        &mut scope.get_mut(s).form.as_mut().unwrap().fields[i].input
                    })
                    .on_input_change(move |s: &mut State, _| {
                        let form = scope.get_mut(s).form.as_mut().unwrap();
                        form.fields[i].update();
                        form.error = None
                    })
                    .on_submit(move |s: &mut State, _| s.answer(scope, false)),
            )
        }
        out
    }
    pub(super) fn view(&self, t: Theme, width: f32, scope: Scope) -> El {
        let pages = self.pages();
        let index = self.page.min(pages.len().saturating_sub(1));
        let topic = pages
            .get(index)
            .map(|i| self.fields[*i].name())
            .unwrap_or("");
        let mut header = if self.review {
            "Review answers".into()
        } else if pages.len() > 1 {
            format!("Question {} of {}", index + 1, pages.len())
        } else {
            "Question".into()
        };
        if self.count > 1 {
            header.push_str(&format!(" · {} queued", self.count - 1))
        }
        let mut out = col()
            .key(format!("form-{}", self.id))
            .w(width)
            .radius(16.)
            .border(1., t.border)
            .px(10.)
            .fill(t.surface)
            .child(
                row()
                    .w_full()
                    .h(44.)
                    .gap(10.)
                    .center_y()
                    .pl(8.)
                    .child(label(&header, 12., 500., t.secondary))
                    .child(label(
                        if self.review { "" } else { topic },
                        12.,
                        400.,
                        t.muted,
                    ))
                    .child(spacer())
                    .child(
                        t.icon("collapse-form", "Toggle question", &glyph::ArrowDown01)
                            .on_press(move |s: &mut State| {
                                let f = scope.get_mut(s).form.as_mut().unwrap();
                                f.collapsed = !f.collapsed
                            }),
                    ),
            );
        if self.collapsed {
            return out;
        }
        let mut body = col()
            .w_full()
            .key("form-content")
            .max_h(320.)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .pb(12.);
        if self.review {
            body = body.child(
                label("Check your answers before sending", 14., 600., t.ink)
                    .px(8.)
                    .pb(10.),
            );
            for (n, i) in pages.iter().enumerate() {
                let f = &self.fields[*i];
                let value = if f.value.is_null() {
                    "Not answered".into()
                } else if let Some(items) = f.value.as_array() {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                } else {
                    f.value
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| f.value.to_string())
                };
                body = body.child(
                    t.button(&format!("review-{n}"), f.name())
                        .w_full()
                        .h(64.)
                        .child(
                            col()
                                .w(0.)
                                .grow(1.)
                                .gap(5.)
                                .child(label(
                                    f.spec["description"].as_str().unwrap_or(f.name()),
                                    12.,
                                    400.,
                                    t.muted,
                                ))
                                .child(label(&value, 13., 500., t.ink)),
                        )
                        .child(label("Edit", 12., 400., t.secondary))
                        .on_press(move |s: &mut State| {
                            let form = scope.get_mut(s).form.as_mut().unwrap();
                            form.review = false;
                            form.page = n
                        }),
                )
            }
        } else if let Some(i) = pages.get(index) {
            body = body.child(self.view_field(*i, t, scope))
        }
        out = out.child(body);
        if let Some(e) = &self.error {
            out = out.child(label(e, 13., 400., t.error))
        }
        let mut footer = row()
            .w_full()
            .center_y()
            .h(50.)
            .gap(8.)
            .child(
                t.button("dismiss", "Dismiss")
                    .child(label("Dismiss", 13., 500., t.secondary))
                    .on_press(move |s: &mut State| s.answer(scope, true)),
            )
            .child(spacer());
        if self.review || index > 0 {
            footer = footer.child(
                t.button("previous-question", "Back")
                    .child(label("Back", 13., 500., t.ink))
                    .on_press(move |s: &mut State| {
                        let f = scope.get_mut(s).form.as_mut().unwrap();
                        if f.review {
                            f.review = false
                        } else {
                            f.page = f.page.saturating_sub(1)
                        }
                        f.error = None
                    }),
            )
        }
        let title = if self.sending {
            "Sending…"
        } else if self.review || pages.len() <= 1 {
            "Send answers ↵"
        } else if index + 1 == pages.len() {
            "Review answers"
        } else {
            "Next"
        };
        out.child(
            footer.child(
                t.button("next-question", title)
                    .fill(t.ink)
                    .hover_fill(t.ink)
                    .child(label(title, 13., 500., t.surface))
                    .on_press(move |s: &mut State| s.answer(scope, false)),
            ),
        )
    }
}
impl Chat {
    pub(super) fn update_form(&mut self, next: Option<Form>) {
        self.form_error = None;
        if let (Some(old), Some(new)) = (&mut self.form, &next)
            && old.id == new.id
        {
            old.count = new.count
        } else {
            self.form = next
        }
    }
    pub fn answering(&self) -> bool {
        self.form.is_some()
    }
}
impl State {
    pub fn answering(&self) -> bool {
        self.chat.form.is_some()
    }
    pub fn load_forms(&mut self) {
        if self.thread.is_none() {
            return;
        }
        let path = format!("/sessions/{}/forms", self.drafts.key);
        self.latest(
            |s| &s.chat.form_read,
            move |api| {
                let forms: Vec<Value> = api.get(&path, &[])?;
                let count = forms.len();
                forms
                    .into_iter()
                    .next()
                    .map(|v| Form::new(v, count))
                    .transpose()
            },
            |s, r| match r {
                Ok(next) => s.chat.update_form(next),
                Err(e) => s.chat.form_error = Some(e),
            },
        )
    }
    fn choose_answer(&mut self, scope: Scope, i: usize, n: usize, tx: &mut Tx) {
        let Some(form) = scope.get_mut(self).form.as_mut() else {
            return;
        };
        if form.sending {
            return;
        }
        form.error = None;
        let f = &mut form.fields[i];
        f.choose(n);
        if f.custom {
            tx.focus_when_shown(format!("answer-{i}"), false)
        }
    }
    pub fn form_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        let scope = if self.panel.side_active() && self.children.chat.answering() {
            Scope::Child
        } else {
            Scope::Main
        };
        let Some(f) = &scope.get(self).form else {
            return false;
        };
        if self.child_reader
            || self.board.title.is_some()
            || self.panel.active() && scope == Scope::Main
            || tx.text_focused()
            || self.confirming_access()
            || f.collapsed
            || e.mods.cmd
            || e.mods.ctrl
            || tx.key_repeat()
        {
            return false;
        }
        match &e.key {
            Key::Enter => self.answer(scope, false),
            Key::Text(s) if !f.review && s.len() == 1 && matches!(s.as_bytes()[0], b'1'..=b'9') => {
                if let Some(i) = f.pages().get(f.page) {
                    self.choose_answer(scope, *i, (s.as_bytes()[0] - b'1') as usize, tx)
                }
            }
            _ => return false,
        }
        true
    }
    fn answer(&mut self, scope: Scope, dismiss: bool) {
        let session = scope.id(self).to_owned();
        let Some(f) = scope.get_mut(self).form.as_mut() else {
            return;
        };
        if f.sending {
            return;
        }
        let pages = f.pages();
        if !dismiss {
            let last = f.page + 1 >= pages.len();
            for (n, &i) in pages.iter().enumerate() {
                if (last || f.review || f.page == n)
                    && let Some(e) = f.fields[i].validate()
                {
                    f.error = Some(e.into());
                    f.page = n;
                    f.review = false;
                    return;
                }
            }
            f.error = None;
            if !last {
                f.page += 1;
                return;
            }
            if pages.len() > 1 && !f.review {
                f.review = true;
                return;
            }
        }
        let answer: serde_json::Map<_, _> = f
            .fields
            .iter()
            .filter(|q| f.applies(q) && !q.value.is_null() && q.kind != "external")
            .map(|q| (q.key.clone(), q.value.clone()))
            .collect();
        let id = f.id.clone();
        let path = format!("/sessions/{session}/forms/{id}");
        f.sending = true;
        self.request(
            move |api| {
                if dismiss {
                    api.delete(&path)
                } else {
                    api.post(&path, json!({"answer":answer}))
                }
            },
            move |s, r| {
                if scope.id(s) == session
                    && let Some(f) = &mut scope.get_mut(s).form
                    && f.id == id
                {
                    f.sending = false;
                    match r {
                        Err(e) => f.error = Some(e),
                        Ok(_) => {
                            scope.get_mut(s).form = None;
                            if scope == Scope::Child {
                                s.load_children(false)
                            } else {
                                s.load_forms();
                                s.refresh()
                            }
                        }
                    }
                }
            },
        )
    }
}
