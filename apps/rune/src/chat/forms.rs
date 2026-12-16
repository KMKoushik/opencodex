use super::*;
use rune::{Key, TextEdit, Tx, text_input};
use serde_json::json;
mod calendar;

pub(super) struct Form {
    id: String,
    reader: bool,
    title: String,
    fields: Vec<Field>,
    page: usize,
    review: bool,
    collapsed: bool,
    count: usize,
    sending: bool,
    error: Option<String>,
    calendar: Option<chrono::NaiveDate>,
}
struct Field {
    key: String,
    kind: String,
    spec: Value,
    value: Value,
    options: Vec<Value>,
    custom: bool,
    input: TextEdit,
    pattern: Option<regex::Regex>,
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
            match spec.get_mut("options").map(Value::take) {
                Some(Value::Array(items)) => items,
                _ => vec![],
            }
        };
        let custom = !options.is_empty()
            && spec["custom"] == true
            && value.as_array().map_or_else(
                || {
                    value
                        .as_str()
                        .is_some_and(|v| !v.is_empty() && !options.iter().any(|o| o["value"] == v))
                },
                |values| {
                    values
                        .iter()
                        .any(|v| !options.iter().any(|o| o["value"] == *v))
                },
            );
        let pattern = spec["pattern"]
            .as_str()
            .filter(|v| {
                v.len() <= 8192
                    && kind == "string"
                    && options.is_empty()
                    && !matches!(spec["format"].as_str(), Some("date" | "date-time"))
            })
            .and_then(|pattern| {
                regex::RegexBuilder::new(&format!(r"\A(?:{pattern})\z"))
                    .size_limit(512 * 1024)
                    .build()
                    .ok()
            });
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
            pattern,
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
    fn review(&self) -> String {
        let display = |v: &Value| {
            self.options
                .iter()
                .find(|o| o["value"] == *v)
                .and_then(|o| o["label"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| match v {
                    Value::String(v) => v.clone(),
                    Value::Number(n) if n.as_f64().is_some_and(|v| v.fract() == 0.) => {
                        n.as_f64().unwrap().to_string()
                    }
                    _ => v.to_string(),
                })
        };
        match &self.value {
            _ if self.kind == "external" => "External step".into(),
            Value::Array(a) if !a.is_empty() => {
                a.iter().map(display).collect::<Vec<_>>().join("\n")
            }
            Value::Array(_) | Value::Null => "Not answered".into(),
            Value::String(v) if v.is_empty() => "Not answered".into(),
            v => display(v),
        }
    }
    fn choose(&mut self, i: usize) {
        let Some(option) = self.options.get(i) else {
            if i == self.options.len() && !self.options.is_empty() && self.spec["custom"] == true {
                self.custom = self.kind != "multiselect" || !self.custom;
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
                    .value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| self.options.iter().any(|o| o["value"] == **v))
                    .cloned()
                    .collect();
                if self.options.is_empty() || self.custom {
                    let mut seen = items
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect::<HashSet<_>>();
                    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
                        if seen.insert(line.to_owned()) {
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
    fn validate(&self) -> Option<String> {
        let v = &self.value;
        if self.kind == "external" || self.spec["hidden"] == true {
            return None;
        }
        if v.is_null() || v.as_str() == Some("") || v.as_array().is_some_and(Vec::is_empty) {
            return (self.spec["required"] == true)
                .then(|| "Choose or enter an answer to continue.".into());
        }
        if matches!(self.kind.as_str(), "integer" | "number") {
            let Some(n) = v.as_f64() else {
                return Some("Enter a number.".into());
            };
            if self.kind == "integer" && n.fract() != 0. {
                return Some("Enter a whole number.".into());
            }
            if let Some(m) = self.spec["minimum"].as_f64().filter(|m| n < *m) {
                return Some(format!("Enter {m} or more."));
            }
            if let Some(m) = self.spec["maximum"].as_f64().filter(|m| n > *m) {
                return Some(format!("Enter {m} or less."));
            }
            return None;
        }
        if self.kind == "multiselect" {
            let Some(a) = v.as_array() else {
                return Some("Choose one or more answers.".into());
            };
            if let Some(m) = self.spec["minItems"]
                .as_u64()
                .filter(|&m| m > a.len() as u64)
            {
                return Some(format!("Choose at least {m} answers."));
            }
            if let Some(m) = self.spec["maxItems"]
                .as_u64()
                .filter(|&m| m < a.len() as u64)
            {
                return Some(format!("Choose no more than {m} answers."));
            }
        }
        if let Some(text) = v.as_str() {
            if self.spec["required"] == true && text.trim().is_empty() {
                return Some("Enter an answer to continue.".into());
            }
            let count = text.encode_utf16().count() as u64;
            if let Some(m) = self.spec["minLength"].as_u64().filter(|&m| m > count) {
                return Some(format!("Use at least {m} characters."));
            }
            if let Some(m) = self.spec["maxLength"].as_u64().filter(|&m| m < count) {
                return Some(format!("Use no more than {m} characters."));
            }
            if self.pattern.as_ref().is_some_and(|re| !re.is_match(text)) {
                return Some("Match the requested format.".into());
            }
            if self.options.is_empty() {
                match self.spec["format"].as_str() {
                    Some("email") if !email(text) => return Some("Enter an email address.".into()),
                    Some("uri") if url::Url::parse(text).is_err() => {
                        return Some("Enter a valid URL.".into());
                    }
                    Some("date") if calendar::parse(text).is_none() => {
                        return Some("Use YYYY-MM-DD.".into());
                    }
                    Some("date-time")
                        if !text.split_once('T').is_some_and(|(day, time)| {
                            calendar::parse(day).is_some() && calendar::time(time).is_some()
                        }) =>
                    {
                        return Some("Use YYYY-MM-DDTHH:MM.".into());
                    }
                    _ => {}
                }
            }
        }
        None
    }
}
fn email(text: &str) -> bool {
    let Some((local, domain)) = text.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && local
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&c))
        && domain.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}
pub(super) fn read(api: &Api, session: &str, scope: Scope) -> Result<Option<Form>> {
    let forms: Vec<Value> = api.get(&format!("/sessions/{session}/forms"), &[])?;
    let count = forms.len();
    forms
        .into_iter()
        .next()
        .map(|v| Form::new(v, count, scope))
        .transpose()
}
impl Form {
    fn new(mut v: Value, count: usize, scope: Scope) -> Result<Self> {
        let Some(Value::Array(fields)) = v.get_mut("fields").map(Value::take) else {
            return Err("Missing questions".into());
        };
        Ok(Self {
            id: v["id"].as_str().ok_or("Missing form ID")?.into(),
            reader: scope == Scope::Child,
            title: v["title"].as_str().unwrap_or("Questions").into(),
            fields: fields.into_iter().map(Field::new).collect::<Result<_>>()?,
            page: 0,
            review: false,
            collapsed: false,
            count,
            sending: false,
            error: None,
            calendar: None,
        })
    }
    fn key(&self) -> String {
        if self.reader {
            format!("reader-form-{}", self.id)
        } else {
            format!("form-{}", self.id)
        }
    }
    pub(super) fn refresh(&mut self, next: Self) {
        if self.id == next.id {
            self.count = next.count
        } else {
            *self = next
        }
    }
    fn applies(&self, f: &Field) -> bool {
        f.spec["when"].as_array().into_iter().flatten().all(|c| {
            let equal = self.fields.iter().any(|q| {
                q.key == c["key"]
                    && (q.value == c["value"]
                        || q.value
                            .as_f64()
                            .is_some_and(|v| Some(v) == c["value"].as_f64()))
            });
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
            .font(TextStyle::new(14., 500.).lh(21.))
            .color(t.ink)
            .wrap_anywhere()
            .w_full()
            .px(8.)
            .pb(10.),
        );
        if f.kind == "external" {
            if let Some(url) = f.spec["url"]
                .as_str()
                .and_then(|v| url::Url::parse(v).ok())
                .filter(|url| matches!(url.scheme(), "https" | "http"))
            {
                let title = f.spec["title"].as_str().unwrap_or("Open link");
                return out.child(
                    t.button("external", title)
                        .help(url.to_string())
                        .child(label(&format!("{title} ↗"), 13., 500., t.accent))
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            timeline::link(s, url.as_str(), tx)
                        }),
                );
            }
            return out.child(label(
                "Open this request in OpenCode to continue.",
                13.,
                400.,
                t.secondary,
            ));
        }
        if !f.options.is_empty() && f.kind != "boolean" {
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
        for n in 0..f.options.len() + usize::from(!f.options.is_empty() && f.spec["custom"] == true)
        {
            let o = f.options.get(n);
            let checked = o.map_or(f.custom, |v| {
                (multi || !f.custom) && f.selected(&v["value"])
            });
            let name = o
                .and_then(|v| v["label"].as_str().or(v["value"].as_str()))
                .unwrap_or("Type your own answer");
            let mut icon = row()
                .size(15., 15.)
                .radius(if multi { 4. } else { 8. })
                .border(1., t.secondary)
                .center();
            if checked {
                icon = if multi {
                    icon.fill(t.ink)
                        .child(symbol(&glyph::Tick02, 12., t.surface))
                } else {
                    icon.border(1., t.ink)
                        .child(el().size(9., 9.).radius(5.).fill(t.ink))
                }
            }
            let mut copy = col().grow(1.).w(0.).gap(4.).child(
                text(name.to_owned())
                    .font(TextStyle::new(13., 400.).lh(18.))
                    .color(t.ink)
                    .w_full()
                    .wrap_anywhere(),
            );
            let description = o.and_then(|v| v["description"].as_str());
            if let Some(desc) = description {
                copy = copy.child(
                    text(desc.to_owned())
                        .font(TextStyle::new(12., 400.).lh(17.))
                        .color(t.muted)
                        .w_full()
                        .wrap_anywhere(),
                )
            }
            let mut button = row()
                .key(format!("option-{i}-{n}"))
                .role(if multi { "checkbox" } else { "radio" })
                .label(name.to_owned())
                .focusable(true)
                .hover_fill(t.hover)
                .radius(8.)
                .padding(10.)
                .min_h(40.)
                .w_full()
                .gap(10.)
                .child(col().pt(2.).child(icon))
                .child(copy)
                .on_press(move |s: &mut State, tx: &mut Tx| s.choose_answer(scope, i, n, tx));
            if o.is_some() && f.kind != "boolean" && n < 9 {
                button = button.child(label(&(n + 1).to_string(), 11., 400., t.muted))
            }
            out = out.child(if checked {
                button.fill(t.selected)
            } else {
                button
            })
        }
        if f.options.is_empty() || f.custom {
            let multiline = multi || f.custom;
            let id = self.id.clone();
            let placeholder = if multi {
                "One answer per line…"
            } else if f.kind == "string" {
                f.spec["placeholder"]
                    .as_str()
                    .unwrap_or(match f.spec["format"].as_str() {
                        Some("date") => "YYYY-MM-DD",
                        Some("date-time") => "YYYY-MM-DDTHH:MM",
                        _ => "Type your answer…",
                    })
            } else {
                ""
            };
            let mut input = text_input(&f.input, TextStyle::new(13., 400.).lh(20.))
                .key(format!("answer-{i}"))
                .label(f.name().to_owned())
                .placeholder(placeholder, t.muted)
                .color(t.ink)
                .w_full()
                .min_h(40.)
                .max_h(140.)
                .padding(10.)
                .fill(t.elevated)
                .return_inserts_newline(multiline)
                .radius(9.)
                .border(1., t.border)
                .on_edit_opt(move |s: &mut State| {
                    let form = scope
                        .get_mut(s)
                        .dock_mut()
                        .filter(|f| f.id == id && !f.sending)?;
                    Some(&mut form.fields.get_mut(i)?.input)
                })
                .on_input_change(move |s: &mut State, _| {
                    let Some(form) = scope.get_mut(s).dock_mut() else {
                        return;
                    };
                    let Some(field) = form.fields.get_mut(i) else {
                        return;
                    };
                    field.update();
                    form.calendar = None;
                    form.error = None
                })
                .on_key_preview(move |s: &mut State, e, tx| {
                    if e.key != Key::Enter {
                        return false;
                    }
                    if tx.key_repeat() {
                        return true;
                    }
                    if !e.mods.cmd && !e.mods.ctrl {
                        return false;
                    }
                    s.answer(scope, false);
                    true
                })
                .on_submit(move |s: &mut State, _| s.answer(scope, false));
            if multiline {
                input = input.wrap()
            } else if f.kind == "string"
                && let Some(max) = f.spec["maxLength"].as_u64()
            {
                input = input.input_budget(rune::InputBudget::utf16(max as usize))
            }
            if f.options.is_empty()
                && matches!(f.spec["format"].as_str(), Some("date" | "date-time"))
            {
                input = self.date_input(i, input, t, scope)
            }
            out = out.child(col().w_full().px(8.).py(6.).child(input))
        }
        out
    }
    fn view(&self, t: Theme, width: f32, height: f32, scope: Scope, count: usize) -> El {
        let pages = self.pages();
        let index = self.page.min(pages.len().saturating_sub(1));
        let topic = pages
            .get(index)
            .map(|i| &self.fields[*i].spec)
            .filter(|spec| spec["description"].is_string())
            .and_then(|spec| spec["title"].as_str())
            .unwrap_or("");
        let header = if self.review {
            "Review answers".into()
        } else if pages.len() > 1 {
            format!("Question {} of {}", index + 1, pages.len())
        } else {
            "Question".into()
        };
        let queued = if count > 1 {
            format!("{} more pending", count - 1)
        } else {
            String::new()
        };
        let mut out = col()
            .key(self.key())
            .w(width)
            .radius(18.)
            .border(1., t.border)
            .px(10.)
            .fill(t.surface)
            .child(
                row()
                    .w_full()
                    .h(44.)
                    .gap(10.)
                    .center_y()
                    .px(4.)
                    .child(label(&header, 12., 500., t.secondary))
                    .child(label(
                        if self.review || width < 320. && count > 1 {
                            ""
                        } else {
                            topic
                        },
                        12.,
                        400.,
                        t.muted,
                    ))
                    .child(
                        label(&queued, 12., 400., t.muted)
                            .grow(1.)
                            .help(queued.clone()),
                    )
                    .child(
                        t.icon(
                            "collapse-form",
                            if self.collapsed {
                                "Expand question"
                            } else {
                                "Collapse question"
                            },
                            if self.collapsed {
                                &glyph::ArrowUp02
                            } else {
                                &glyph::ArrowDown01
                            },
                        )
                        .on_press(move |s: &mut State| {
                            let f = scope.get_mut(s).dock_mut().unwrap();
                            f.calendar = None;
                            f.collapsed = !f.collapsed
                        }),
                    ),
            );
        let mut body = col()
            .w_full()
            .key(format!(
                "form-content-{index}-{}-{}",
                self.review, self.collapsed
            ))
            .max_h(height.clamp(60., 480.))
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .disabled(self.sending)
            .pt(if self.collapsed { 0. } else { 4. })
            .pb(12.);
        if self.collapsed {
            let title = if self.review {
                "Your answers are ready to send"
            } else {
                pages
                    .get(index)
                    .map(|&i| &self.fields[i].spec)
                    .and_then(|v| v["description"].as_str().or(v["title"].as_str()))
                    .unwrap_or(&self.title)
            };
            body = body.child(label(title, 13., 400., t.secondary).px(8.));
        } else if self.review {
            let key = self.key();
            body = body.on_mount(move |_: &mut State, tx| {
                tx.focus_when_shown_in(key.clone(), "next-question", false)
            });
            body = body.child(
                label("Check your answers before sending", 14., 500., t.ink)
                    .px(8.)
                    .pb(15.),
            );
            for (n, i) in pages.iter().enumerate() {
                let f = &self.fields[*i];
                let value = f.review();
                body = body.child(
                    col()
                        .w_full()
                        .px(8.)
                        .child(el().h(1.).w_full().fill(t.border))
                        .child(
                            row()
                                .key(format!("review-{n}"))
                                .role("button")
                                .label(format!("Edit {}", f.name()))
                                .focusable(true)
                                .hover_fill(t.hover)
                                .w_full()
                                .py(12.)
                                .child(
                                    col()
                                        .w(0.)
                                        .grow(1.)
                                        .gap(6.)
                                        .child(
                                            text(
                                                f.spec["description"]
                                                    .as_str()
                                                    .unwrap_or(f.name())
                                                    .to_owned(),
                                            )
                                            .w_full()
                                            .wrap_anywhere()
                                            .font(TextStyle::new(13., 400.).lh(19.5))
                                            .color(t.secondary),
                                        )
                                        .child(
                                            text(value)
                                                .w_full()
                                                .wrap_anywhere()
                                                .font(TextStyle::new(13., 400.).lh(19.5))
                                                .color(
                                                    if f.kind == "external" || f.value.is_null() {
                                                        t.muted
                                                    } else {
                                                        t.ink
                                                    },
                                                ),
                                        ),
                                )
                                .child(label("Edit", 13., 400., t.secondary).px(9.).pt(5.))
                                .on_press(move |s: &mut State| {
                                    let form = scope.get_mut(s).dock_mut().unwrap();
                                    form.review = false;
                                    form.page = n;
                                    form.error = None;
                                }),
                        ),
                )
            }
        } else if let Some(i) = pages.get(index) {
            let field = &self.fields[*i];
            let target = if field.kind == "external" {
                "external".to_owned()
            } else if field.options.is_empty() || field.custom {
                format!("answer-{i}")
            } else {
                let n = field
                    .options
                    .iter()
                    .position(|v| field.selected(&v["value"]))
                    .unwrap_or_default();
                format!("option-{i}-{n}")
            };
            let key = self.key();
            body = body.on_mount(move |_: &mut State, tx| {
                tx.focus_when_shown_in(key.clone(), target.clone(), false)
            });
            body = body.child(self.view_field(*i, t, scope))
        } else {
            body = body.child(label(&self.title, 14., 500., t.ink).px(8.).wrap_anywhere())
        }
        if !self.collapsed
            && let Some(e) = &self.error
        {
            body = body.child(
                label(e, 13., 400., t.error)
                    .key("question-error")
                    .px(8.)
                    .py(8.)
                    .wrap_anywhere(),
            )
        }
        out = out.child(body);
        let mut footer = row()
            .w_full()
            .center_y()
            .disabled(self.sending)
            .h(48.)
            .px(4.)
            .gap(8.)
            .child(
                t.button("dismiss", "Dismiss")
                    .child(label("Dismiss", 13., 500., t.secondary))
                    .on_press(move |s: &mut State| s.answer(scope, true)),
            )
            .child(spacer());
        if !self.collapsed && !pages.is_empty() && (self.review || index > 0) {
            footer = footer.child(
                t.button("previous-question", "Back")
                    .child(label("Back", 13., 500., t.ink))
                    .on_press(move |s: &mut State| {
                        let f = scope.get_mut(s).dock_mut().unwrap();
                        f.calendar = None;
                        if f.review {
                            f.review = false;
                            f.page = f.pages().len().saturating_sub(1)
                        } else {
                            f.page = f.page.saturating_sub(1)
                        }
                        f.error = None
                    }),
            )
        }
        let title = if self.sending {
            "Sending…"
        } else if self.collapsed {
            "Continue"
        } else if self.review {
            "Send answers ↵"
        } else if index + 1 >= pages.len() {
            "Review answers"
        } else {
            "Next"
        };
        let caption = if width < 280. && self.review && !self.sending && !self.collapsed {
            "Send ↵"
        } else {
            title
        };
        out.child(el().h(1.).w_full().fill(t.border)).child(
            footer.child(
                t.button("next-question", title)
                    .h(28.)
                    .fill(t.ink)
                    .hover_fill(t.ink)
                    .child(label(caption, 13., 500., t.surface))
                    .on_press(move |s: &mut State| s.answer(scope, false)),
            ),
        )
    }
}
impl Chat {
    fn dock(&self) -> Option<&Form> {
        self.form
            .as_ref()
            .or_else(|| self.activity.questions.get(self.activity.question_owner()?))
    }
    fn dock_mut(&mut self) -> Option<&mut Form> {
        self.form.as_mut().or_else(|| self.activity.question_mut())
    }
    pub(super) fn questions(&self, t: Theme, width: f32, height: f32, scope: Scope) -> Option<El> {
        let form = self.dock()?;
        let count = self
            .form
            .iter()
            .chain(self.activity.questions.values())
            .map(|f| f.count)
            .sum();
        Some(form.view(t, width, height, scope, count))
    }
    pub(super) fn update_form(&mut self, next: Option<Form>) {
        self.form_error = None;
        match (&mut self.form, next) {
            (Some(old), Some(new)) => old.refresh(new),
            (slot, next) => *slot = next,
        }
    }
}
impl State {
    pub fn answering(&self) -> bool {
        self.chat.dock().is_some()
    }
    pub fn load_forms(&mut self) {
        if self.thread.is_none() {
            return;
        }
        let session = self.drafts.key.clone();
        self.latest(
            |s| &s.chat.form_read,
            move |api| read(api, &session, Scope::Main),
            |s, r| match r {
                Ok(next) => s.chat.update_form(next),
                Err(e) => s.chat.form_error = Some(e),
            },
        )
    }
    fn choose_answer(&mut self, scope: Scope, i: usize, n: usize, tx: &mut Tx) {
        let Some(form) = scope.get_mut(self).dock_mut() else {
            return;
        };
        if form.sending {
            return;
        }
        form.error = None;
        let Some(f) = form.fields.get_mut(i) else {
            return;
        };
        f.choose(n);
        if f.custom && n == f.options.len() {
            tx.focus_when_shown_in(form.key(), format!("answer-{i}"), false)
        } else if n < f.options.len() {
            tx.focus_when_shown_in(form.key(), format!("option-{i}-{n}"), false)
        }
    }
    pub fn form_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        let Some((scope, f)) = [Scope::Main, Scope::Child].into_iter().find_map(|scope| {
            let f = scope.get(self).dock()?;
            tx.focus_within(&f.key()).then_some((scope, f))
        }) else {
            return false;
        };
        if self.board.title.is_some()
            || tx.text_focused()
            || self.confirming_access()
            || (e.mods.cmd || e.mods.ctrl || e.mods.alt) && e.key != Key::Enter
        {
            return false;
        }
        if tx.key_repeat() {
            return e.key == Key::Enter;
        }
        match &e.key {
            Key::Enter
                if e.mods.cmd
                    || e.mods.ctrl
                    || tx.focused() == Some("next-question")
                    || tx.focused().is_some_and(|key| key.starts_with("option-")) =>
            {
                self.answer(scope, false)
            }
            Key::Left | Key::Up | Key::Right | Key::Down if !f.collapsed && !f.review => {
                let Some(&i) = f.pages().get(f.page) else {
                    return false;
                };
                let field = &f.fields[i];
                let Some(n) = tx
                    .focused()
                    .and_then(|key| key.strip_prefix(&format!("option-{i}-")))
                    .and_then(|n| n.parse::<usize>().ok())
                else {
                    return false;
                };
                if field.kind == "multiselect" || field.options.is_empty() {
                    return false;
                }
                let count = field.options.len() + usize::from(field.spec["custom"] == true);
                let step = if matches!(e.key, Key::Up | Key::Left) {
                    count - 1
                } else {
                    1
                };
                self.choose_answer(scope, i, (n + step) % count, tx)
            }
            Key::Text(s)
                if !f.collapsed
                    && !f.review
                    && s.len() == 1
                    && matches!(s.as_bytes()[0], b'1'..=b'9') =>
            {
                if let Some(&i) = f.pages().get(f.page) {
                    let n = (s.as_bytes()[0] - b'1') as usize;
                    let field = &f.fields[i];
                    if n >= field.options.len() + usize::from(field.spec["custom"] == true) {
                        return false;
                    }
                    self.choose_answer(scope, i, n, tx)
                }
            }
            _ => return false,
        }
        true
    }
    fn answer(&mut self, scope: Scope, dismiss: bool) {
        let chat = scope.get(self);
        let session = if chat.form.is_some() {
            scope.id(self)
        } else if let Some(owner) = chat.activity.question_owner() {
            owner
        } else {
            return;
        }
        .to_owned();
        let Some(f) = scope.get_mut(self).dock_mut() else {
            return;
        };
        if f.sending {
            return;
        }
        f.calendar = None;
        let pages = f.pages();
        if !dismiss {
            if f.collapsed {
                f.collapsed = false;
                return;
            }
            let last = f.page + 1 >= pages.len();
            for (n, &i) in pages.iter().enumerate() {
                if (last || f.review || f.page == n)
                    && let Some(e) = f.fields[i].validate()
                {
                    f.error = Some(e);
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
            if !f.review {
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
        // The same question can be visible in both the main dock and reader.
        self.question_result(&session, &id, None);
        self.request(
            move |api| {
                if dismiss {
                    api.delete(&path)
                } else {
                    api.post(&path, json!({"answer":answer}))
                }
            },
            move |s, r| {
                s.question_result(&session, &id, Some(r.map(|_| ())));
            },
        )
    }
    fn question_result(&mut self, session: &str, id: &str, result: Option<Result<()>>) {
        let done = matches!(result, Some(Ok(())));
        let update = |f: &mut Form| {
            if f.id != id {
                return false;
            }
            f.sending = result.is_none();
            f.error = result.as_ref().and_then(|r| r.as_ref().err()).cloned();
            done
        };
        if self.drafts.key == session && self.chat.form.as_mut().is_some_and(update) {
            self.chat.form = None;
            self.load_forms();
            self.refresh()
        }
        if self.children.id() == Some(session)
            && self.children.chat.form.as_mut().is_some_and(update)
        {
            self.children.chat.form = None;
            self.load_children(false)
        }
        let tray = &mut self.chat.activity;
        if tray.questions.get_mut(session).is_some_and(update) {
            tray.questions.remove(session);
            tray.request_changed(session);
            self.running_agents()
        }
    }
}
