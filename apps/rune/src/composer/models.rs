use super::*;
use rune::{Align, Key, KeyEvent, Side, el};
use std::collections::HashSet;

// Keep only model choices, never prompts or provider credentials. A change to
// thinking effort alone does not count as a model selection.
#[derive(Clone, Default, Deserialize, Serialize)]
pub(super) struct Usage(Vec<(String, String, u64)>);
impl Usage {
    fn record(&mut self, m: &Model) {
        if m.id.len() + m.provider.len() > 1024 {
            return;
        }
        let mut count = 1;
        self.0.retain(|(p, id, n)| {
            if p == &m.provider && id == &m.id {
                count = n.saturating_add(1);
                false
            } else {
                true
            }
        });
        self.0.push((m.provider.clone(), m.id.clone(), count));
        self.0.sort_by_key(|item| std::cmp::Reverse(item.2));
        self.0.truncate(64);
        let mut bytes = 0;
        self.0.retain(|(p, id, _)| {
            bytes += p.len() + id.len() + 32;
            bytes <= 16_384
        });
    }
}
impl Catalog {
    pub(super) fn logo(&self, id: &str) -> &'static rune::Icon {
        provider_icon(
            self.providers
                .iter()
                .find(|p| p.id == id)
                .and_then(|p| p.canonical.as_deref())
                .unwrap_or(id),
        )
    }
    pub(super) fn prepare(&mut self) {
        self.data.retain(|v| v.enabled);
        let providers: HashMap<_, _> = self
            .providers
            .iter()
            .map(|p| (&p.id, p.name.to_lowercase()))
            .collect();
        for entry in &mut self.data {
            let Model { provider, id, .. } = &entry.model;
            let name = providers.get(provider).unwrap_or(provider);
            entry.search = format!("{name} {provider} {} {id}", entry.name).to_lowercase()
        }
        self.data.sort_by_cached_key(|v| {
            let p = &v.model.provider;
            (
                providers.get(p).unwrap_or(p).clone(),
                p.clone(),
                v.name.to_lowercase(),
            )
        })
    }
    fn provider(&self, i: usize) -> (&str, &str) {
        let id = &self.data[i].model.provider;
        self.providers
            .iter()
            .find(|p| p.id == *id)
            .map_or((id, id), |p| {
                (&p.name, p.canonical.as_deref().unwrap_or(id))
            })
    }
}
#[derive(Clone, Copy)]
enum Item {
    Group {
        provider: Option<usize>,
        count: usize,
    },
    Model {
        choice: usize,
        group: usize,
    },
    Effort(usize),
}
#[derive(Default)]
pub(super) struct Picker {
    query: TextEdit,
    rows: Vec<Item>,
    collapsed: HashSet<Option<usize>>,
    active: usize,
    version: u64,
}
impl Picker {
    fn group(&mut self, provider: Option<usize>, indices: &[usize]) {
        if indices.is_empty() {
            return;
        }
        let group = self.rows.len();
        self.rows.push(Item::Group {
            provider,
            count: indices.len(),
        });
        if !self.collapsed.contains(&provider) {
            self.rows
                .extend(indices.iter().map(|&choice| Item::Model { choice, group }))
        }
    }
}
impl State {
    pub(super) fn open_models(&mut self, tx: &mut Tx) {
        self.drafts.menu = Some(Menu::Model);
        self.drafts.models.query = Default::default();
        self.filter_models(None);
        tx.focus_when_shown("model-search", false)
    }
    pub(super) fn open_thinking(&mut self, tx: &mut Tx) {
        let Some(c) = self.choice().filter(|c| !c.variants.is_empty()) else {
            return;
        };
        let variant = self
            .drafts
            .picker
            .model(self)
            .and_then(|m| m.variant.as_deref());
        let index = c
            .variants
            .iter()
            .position(|v| Some(v.id.as_str()) == variant)
            .map_or(0, |i| i + 1);
        let rows = (0..=c.variants.len()).map(Item::Effort).collect();
        self.drafts.menu = Some(Menu::Thinking);
        let p = &mut self.drafts.models;
        p.rows = rows;
        p.active = index;
        p.version += 1;
        tx.focus_when_shown("picker", false)
    }
    pub(super) fn filter_models(&mut self, keep: Option<usize>) {
        let current = self.drafts.picker.model(self).cloned();
        let catalog = &self.chat.catalog.data;
        let p = &mut self.drafts.models;
        p.rows.clear();
        p.version += 1;
        if keep.is_none() {
            p.collapsed.clear()
        }
        let query = p.query.text.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        if terms.is_empty() {
            let counts: HashMap<_, _> = self
                .drafts
                .usage
                .0
                .iter()
                .map(|(provider, id, n)| ((provider, id), *n))
                .collect();
            let mut ranked: Vec<_> = catalog
                .iter()
                .enumerate()
                .filter_map(|(i, c)| {
                    counts
                        .get(&(&c.model.provider, &c.model.id))
                        .map(|&n| (std::cmp::Reverse(n), i))
                })
                .collect();
            ranked.sort_unstable();
            let mut top: Vec<_> = ranked.iter().take(5).map(|v| v.1).collect();
            if top.is_empty()
                && let Some(m) = current
                && let Some(i) = catalog
                    .iter()
                    .position(|v| v.model.id == m.id && v.model.provider == m.provider)
            {
                top.push(i)
            }
            p.group(None, &top)
        }
        let mut indices = vec![];
        let mut start = 0;
        for group in catalog.chunk_by(|a, b| a.model.provider == b.model.provider) {
            indices.clear();
            indices.extend(group.iter().enumerate().filter_map(|(i, c)| {
                terms
                    .iter()
                    .all(|term| c.search.contains(term))
                    .then_some(i + start)
            }));
            p.group(Some(start), &indices);
            start += group.len()
        }
        p.active = keep
            .or_else(|| {
                p.rows
                    .iter()
                    .position(|item| matches!(item, Item::Model { .. }))
            })
            .unwrap_or(0)
    }
    fn close_picker_menu(&mut self, tx: &mut Tx) {
        let side = self.drafts.picker == Pane::Side;
        let model = self.drafts.menu == Some(Menu::Model);
        self.drafts.menu = None;
        tx.focus_when_shown(trigger(model, side), false)
    }
    fn choose_option(&mut self, i: usize, tx: &mut Tx) {
        let Some(&item) = self.drafts.models.rows.get(i) else {
            return;
        };
        let m = match item {
            Item::Group { provider, .. } => {
                let collapsed = &mut self.drafts.models.collapsed;
                if !collapsed.remove(&provider) {
                    collapsed.insert(provider);
                }
                self.filter_models(Some(i));
                tx.focus_when_shown("model-search", false);
                return;
            }
            Item::Model { choice, .. } => {
                let Some(c) = self.chat.catalog.data.get(choice) else {
                    return;
                };
                self.drafts.usage.record(&c.model);
                c.model.clone()
            }
            Item::Effort(n) => {
                let Some(c) = self.choice() else { return };
                let mut m = c.model.clone();
                m.variant = n
                    .checked_sub(1)
                    .and_then(|i| c.variants.get(i))
                    .map(|v| v.id.clone());
                m
            }
        };
        let key = trigger(
            self.drafts.menu == Some(Menu::Model),
            self.drafts.picker == Pane::Side,
        );
        self.pick(m);
        tx.focus_when_shown(key, false)
    }
    fn picker_key(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        let model = self.drafts.menu == Some(Menu::Model);
        let p = &mut self.drafts.models;
        let i = p.active;
        let last = p.rows.len().saturating_sub(1);
        let next = match e.key {
            Key::Escape | Key::Tab => {
                self.close_picker_menu(tx);
                return true;
            }
            Key::Enter => {
                self.choose_option(i, tx);
                return true;
            }
            Key::Up => i.saturating_sub(1),
            Key::Down => (i + 1).min(last),
            Key::Home if !model => 0,
            Key::End if !model => last,
            Key::Left | Key::Right if model && p.query.text.is_empty() => match p.rows.get(i) {
                Some(Item::Model { group, .. }) if e.key == Key::Left => *group,
                Some(Item::Group { provider, .. })
                    if p.collapsed.contains(provider) == (e.key == Key::Right) =>
                {
                    self.choose_option(i, tx);
                    return true;
                }
                Some(Item::Group { .. }) if e.key == Key::Right => (i + 1).min(last),
                _ => return true,
            },
            _ => return false,
        };
        p.active = next;
        let height = list_height(model, p.rows.len());
        tx.instant();
        tx.scroll_to_y(
            "picker-list",
            ((next as f32 + 0.5) * row_height(model) - height / 2.).max(0.),
        );
        true
    }
}
fn trigger(model: bool, side: bool) -> &'static str {
    match (model, side) {
        (true, false) => "models",
        (true, true) => "side-models",
        (false, false) => "thinking",
        (false, true) => "side-thinking",
    }
}
fn row_height(model: bool) -> f32 {
    if model { 36. } else { 32. }
}
fn list_height(model: bool, count: usize) -> f32 {
    if model {
        if count == 0 {
            67.5
        } else {
            (count as f32 * 44.).min(342.)
        }
    } else {
        row_height(false) * count.min(10) as f32
    }
}
fn context(n: u64) -> String {
    for (base, suffix) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "K")] {
        if n >= base {
            return format!("{}{suffix}", (n as f64 * 10. / base as f64).round() / 10.);
        }
    }
    n.to_string()
}
fn option(s: &State, t: Theme, i: usize) -> El {
    let p = &s.drafts.models;
    let Some(&item) = p.rows.get(i) else {
        return el();
    };
    let current = s.drafts.picker.model(s);
    let mut line = row()
        .role("treeitem")
        .w_full()
        .h(row_height(!matches!(item, Item::Effort(_))))
        .gap(8.)
        .px(8.)
        .center_y()
        .radius(6.);
    let mut selected = false;
    match item {
        Item::Group { provider, count } => {
            let name = if let Some(index) = provider {
                let (name, id) = s.chat.catalog.provider(index);
                line = line.child(symbol(provider_icon(id), 18., t.secondary));
                name
            } else if s.drafts.usage.0.is_empty() {
                "Current model"
            } else {
                "Most used"
            };
            let open = !p.collapsed.contains(&provider);
            line = line
                .label(name.to_owned())
                .expanded(open)
                .child(label(name, 12., 500., t.secondary).shrink())
                .child(spacer())
                .child(label(&count.to_string(), 11., 400., t.muted))
                .child(symbol(
                    if open {
                        &glyph::ArrowDown01
                    } else {
                        &glyph::ArrowRight01
                    },
                    14.,
                    t.secondary,
                ));
        }
        Item::Model { choice, group } => {
            let c = &s.chat.catalog.data[choice];
            let (name, id) = s.chat.catalog.provider(choice);
            selected =
                current.is_some_and(|m| m.provider == c.model.provider && m.id == c.model.id);
            line = if matches!(p.rows[group], Item::Group { provider: None, .. }) {
                line.child(symbol(provider_icon(id), 18., t.secondary))
            } else {
                line.pl(34.)
            };
            line = line
                .label(format!("{}, {name}", c.name))
                .child(label(&c.name, 13., 400., t.ink).shrink());
            if let Some(n) = c.limit["context"].as_u64().filter(|v| *v > 0) {
                line = line.child(label(&context(n), 11., 400., t.muted))
            }
            line = line.child(spacer())
        }
        Item::Effort(n) => {
            let variant = n
                .checked_sub(1)
                .and_then(|i| s.choice()?.variants.get(i))
                .map(|v| v.id.as_str());
            let label_text = title(variant.unwrap_or("Default"));
            selected = current.and_then(|v| v.variant.as_deref()) == variant;
            line = line
                .role("option")
                .label(label_text.clone())
                .pl(5.)
                .child(label(&label_text, 13., 400., t.secondary))
                .child(spacer())
        }
    }
    if selected {
        line = line
            .fill(t.selected)
            .child(symbol(&glyph::Tick02, 16., t.secondary))
    }
    if i == p.active {
        line = line.fill(t.hover)
    }
    line.cursor(rune::Cursor::Pointer)
        .on_pointer_move_local(move |s: &mut State, _, tx| {
            if s.drafts.models.active == i {
                tx.live_only()
            } else {
                s.drafts.models.active = i
            }
        })
        .on_press(move |s: &mut State, tx: &mut Tx| s.choose_option(i, tx))
}
pub(super) fn view(s: &State, t: Theme, menu: Menu) -> El {
    let model = menu == Menu::Model;
    let p = &s.drafts.models;
    let count = p.rows.len();
    let h = list_height(model, count);
    let mut popup = col()
        .key("picker")
        .focusable(!model)
        .w(if model { 400. } else { 168. })
        .h(h + if model { 76. } else { 12. })
        .padding(1.)
        .fill(t.elevated)
        .border(1., t.border)
        .radius(12.)
        .shadow(5., 18., t.shadow)
        .modal_tx(true, State::close_picker_menu);
    if model {
        popup = popup
            .child(
                row()
                    .w_full()
                    .h(43.)
                    .center_y()
                    .gap(10.)
                    .px(14.)
                    .child(symbol(&glyph::Search01, 16., t.muted))
                    .child(
                        text_input(&p.query, TextStyle::new(13., 400.))
                            .key("model-search")
                            .label("Search model")
                            .placeholder("Search models…", t.muted)
                            .color(t.ink)
                            .w(0.)
                            .grow(1.)
                            .on_edit(|s: &mut State| &mut s.drafts.models.query)
                            .on_input_change(|s: &mut State, tx| {
                                s.filter_models(None);
                                tx.instant();
                                tx.scroll_to_y("picker-list", 0.)
                            })
                            .on_key_preview(State::picker_key),
                    ),
            )
            .child(el().w_full().h(1.).fill(t.accent))
    } else {
        popup = popup.py(6.).on_key_preview(State::picker_key)
    }
    let mut list = col()
        .key("picker-list")
        .role(if model { "tree" } else { "listbox" })
        .label(if model {
            "Models by provider"
        } else {
            "Thinking level"
        })
        .h(h)
        .w_full()
        .px(if model { 6. } else { 5. })
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    if count == 0 {
        list = list.child(
            label("No matching models", 13., 400., t.secondary)
                .px(8.)
                .py(24.),
        )
    } else {
        list = list.child(
            col()
                .key("choices")
                .w_full()
                .growth(Default::default())
                .virtual_rows(
                    count,
                    row_height(model),
                    |_: &State, i| format!("option-{i}").into(),
                    move |s: &State, i| option(s, t, i),
                )
                .virtual_rows_version((p.version, p.active)),
        )
    }
    popup = popup.child(list);
    if model {
        popup = popup.child(el().w_full().h(1.).fill(t.border)).child(
            row()
                .w_full()
                .h(29.)
                .center_y()
                .px(14.)
                .gap(16.)
                .child(label("↑↓ Navigate", 11., 400., t.muted))
                .child(label("↵ Select", 11., 400., t.muted))
                .child(label("esc Close", 11., 400., t.muted)),
        )
    }
    popup.anchored_fit(
        trigger(model, s.drafts.picker == Pane::Side),
        Side::Top,
        if model { Align::Start } else { Align::End },
        if model { 8. } else { 4. },
    )
}
