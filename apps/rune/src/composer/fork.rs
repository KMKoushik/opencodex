use super::*;
use rune::{Key, KeyEvent, el, text};

pub(super) struct Picker {
    revision: u64,
    selected: usize,
    error: Option<String>,
}
impl State {
    pub(super) fn start_fork(&mut self, tx: &mut Tx) {
        let draft = &mut self.drafts.current;
        draft.error = None;
        self.drafts.fork = Some(Picker {
            revision: draft.revision,
            selected: 0,
            error: None,
        });
        tx.focus_when_shown("fork-0", false);
    }
    fn dismiss_fork(&mut self) {
        if !self.drafts.sending() {
            self.drafts.fork = None
        }
    }
    fn fork_at(&mut self, i: usize) {
        if self.drafts.sending() || i >= self.chat.fork_count() {
            return;
        }
        let Some(picker) = &mut self.drafts.fork else {
            return;
        };
        let revision = picker.revision;
        if self.drafts.current.revision != revision {
            picker.error = Some("The draft changed. Close this dialog and run /fork again.".into());
            return;
        }
        picker.selected = i;
        let mut input = json!({"action":"fork"});
        if i != 0 {
            let Some((before, _)) = self.chat.fork_prompt(i) else {
                self.earlier_prompts();
                return;
            };
            input["before"] = json!(before);
        }
        picker.error = None;
        self.drafts.current.sending = true;
        let key = self.drafts.key.clone();
        let path = format!("/sessions/{key}/action");
        let generation = self.generation;
        self.request(
            move |api| thread_info(api.post(&path, input)?),
            move |s, r| {
                let Some(draft) = s.drafts.existing(&key) else {
                    return;
                };
                draft.sending = false;
                if r.is_ok() && draft.revision == revision {
                    draft.clear_command();
                    s.store.dirty = true
                }
                if s.generation != generation || s.drafts.key != key {
                    s.sidebar_due();
                    return;
                }
                match r {
                    Ok(thread) => {
                        s.sidebar.upsert(s.project, thread.clone());
                        s.open(s.project, thread);
                    }
                    Err(e) => {
                        if let Some(p) = s.drafts.fork.as_mut() {
                            p.error = Some(e)
                        }
                    }
                }
            },
        )
    }
    pub fn fork_key(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(picker) = &mut self.drafts.fork else {
            return false;
        };
        if self.drafts.current.sending {
            return true;
        }
        let n = self.chat.fork_count();
        let i = picker.selected.min(n - 1);
        let next = match e.key {
            Key::Escape => {
                self.dismiss_fork();
                tx.focus_when_shown(format!("draft-{}", self.drafts.key), false);
                return true;
            }
            Key::Enter => {
                if !tx.key_repeat() {
                    if tx.focused() == Some("close-fork") {
                        self.dismiss_fork()
                    } else {
                        self.fork_at(i)
                    }
                }
                return true;
            }
            Key::Tab => return false,
            Key::Up => (i + n - 1) % n,
            Key::Down => (i + 1) % n,
            Key::Home => 0,
            Key::End => n - 1,
            _ => return true,
        };
        picker.selected = next;
        let key = format!("fork-{next}");
        tx.scroll_into_view_in("fork-options", format!("fork-row-{next}"));
        tx.focus_when_shown(key, false);
        true
    }
}
fn option(s: &State, t: Theme, i: usize) -> El {
    let Some(p) = &s.drafts.fork else { return el() };
    let selected = p.selected.min(s.chat.fork_count() - 1) == i;
    let loading = s.chat.fork_history().1;
    let name = if s.drafts.sending() && selected {
        "Forking…".into()
    } else if i == 0 {
        "Fork from latest".into()
    } else if let Some((_, body)) = s.chat.fork_prompt(i) {
        let snippet = body.chars().take(160).collect::<String>();
        let title = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
        format!(
            "Before: {}",
            if title.is_empty() {
                "Attachments"
            } else {
                &title
            }
        )
    } else if loading {
        "Loading…".into()
    } else {
        "Load earlier messages".into()
    };
    let mut b = t
        .button(&format!("fork-{i}"), &name)
        .h(32.)
        .px(14.)
        .w_full()
        .child(
            label(
                &name,
                13.,
                if selected { 500. } else { 400. },
                if selected { t.ink } else { t.secondary },
            )
            .truncate(),
        )
        .on_focus_within_change(move |s: &mut State, on, _| {
            if on
                && !s.drafts.sending()
                && let Some(p) = s.drafts.fork.as_mut()
            {
                p.selected = i
            }
        })
        .on_press(move |s: &mut State| s.fork_at(i));
    if selected {
        b = b.fill(t.selected)
    }
    el().w_full()
        .h(if i + 1 == s.chat.fork_count() {
            32.
        } else {
            40.
        })
        .child(b)
}
pub fn view(s: &State, t: Theme, h: f32) -> Option<El> {
    let p = s.drafts.fork.as_ref()?;
    let count = s.chat.fork_count();
    let (version, loading, err) = s.chat.fork_history();
    let options = col()
        .key("fork-options")
        .w_full()
        .h((count as f32 * 40. - 8.).min(h * 0.5))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .w_full()
                .growth(Default::default())
                .virtual_rows(
                    count,
                    40.,
                    |_: &State, i| format!("fork-row-{i}").into(),
                    move |s: &State, i| option(s, t, i),
                )
                .virtual_rows_version((version, p.selected, loading, s.drafts.sending())),
        );
    let instructions =
        "Continue in a new thread from the latest state, or fork just before an earlier message.";
    let mut dialog = col()
        .key("fork-dialog")
        .w(440.)
        .padding(20.)
        .gap(16.)
        .radius(14.)
        .fill(t.elevated)
        .border(1., t.border)
        .shadow(8., 30., t.shadow)
        .modal(true, State::dismiss_fork)
        .child(
            row()
                .w_full()
                .center_y()
                .pb(4.)
                .child(label("Fork conversation", 16., 600., t.ink))
                .child(spacer())
                .child(
                    t.icon("close-fork", "Close", &glyph::Cancel01)
                        .on_press(State::dismiss_fork),
                ),
        )
        .child(
            text(instructions)
                .w_full()
                .wrap()
                .font(TextStyle::new(12., 400.).lh(18.))
                .color(t.muted),
        )
        .child(options);
    if let Some(error) = p.error.as_deref().or(err) {
        dialog = dialog.child(
            text(error.to_owned())
                .color(t.error)
                .w_full()
                .wrap()
                .max_h(68.)
                .font(TextStyle::new(13., 400.)),
        )
    }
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
                    .fill(rune::Color::srgb(0).alpha(0.5))
                    .on_press(State::dismiss_fork),
            )
            .child(dialog),
    )
}
