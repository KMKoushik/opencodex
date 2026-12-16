use super::*;

pub(crate) struct Group {
    pub(super) kind: usize,
    edit: Option<(usize, TextEdit)>,
    error: Option<String>,
}

impl State {
    pub fn review_group_open(&self) -> bool {
        self.drafts.review_group.is_some()
    }
    pub(super) fn open_review_group(&mut self, kind: usize) {
        if let Some(b) = &self.browser {
            b.freeze(self.wake.clone())
        }
        self.drafts.review_group = Some(Group {
            kind,
            edit: None,
            error: None,
        });
    }
    fn close_review_group(&mut self, tx: &mut Tx) {
        if let Some(g) = self.drafts.review_group.take() {
            tx.focus_when_shown(format!("reviews-{}", g.kind), false)
        }
    }
    fn save_entry(&mut self, tx: &mut Tx) {
        let Some(g) = &mut self.drafts.review_group else {
            return;
        };
        let Some((i, edit)) = &g.edit else { return };
        let d = &mut self.drafts.current;
        let Some(mut target) = d.comments.get(*i).cloned() else {
            return;
        };
        target.text = edit.text.trim().into();
        if let Err(error) = d.update_review(Some(*i), target) {
            g.error = Some(error);
            return;
        }
        tx.focus_when_shown(format!("review-{i}"), false);
        g.edit = None;
        g.error = None;
        self.sync_annotations()
    }
    fn remove_entry(&mut self, i: usize, tx: &mut Tx) {
        let Some(g) = &mut self.drafts.review_group else {
            return;
        };
        let kind = g.kind;
        if let Some((index, _)) = &mut g.edit {
            if *index == i {
                g.edit = None;
                g.error = None;
                tx.focus_when_shown(format!("review-{i}"), false);
                return;
            }
            if *index > i {
                *index -= 1
            }
        }
        self.remove_comment(i);
        if !self
            .drafts
            .current
            .comments
            .iter()
            .any(|c| c.group() == kind)
        {
            self.drafts.review_group = None;
            tx.focus_when_shown(format!("draft-{}", self.drafts.key), false)
        }
    }
    pub fn review_group_key(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(g) = &self.drafts.review_group else {
            return false;
        };
        match e.key {
            Key::Escape => {
                if let Some((i, _)) = g.edit {
                    self.remove_entry(i, tx)
                } else {
                    self.close_review_group(tx)
                }
            }
            Key::Enter if g.edit.is_some() && !e.mods.shift => self.save_entry(tx),
            _ => return false,
        }
        true
    }
}

pub(super) fn overlay(s: &State, t: Theme, (w, h): (f32, f32), root: El) -> El {
    let Some(g) = &s.drafts.review_group else {
        return root;
    };
    let mut card = col()
        .key("comments")
        .role("dialog")
        .w((w - 32.).clamp(120., 400.))
        .max_h((h - 240.).clamp(120., 420.))
        .radius(12.)
        .padding(1.)
        .fill(t.elevated)
        .border(1., t.border)
        .shadow(6., 18., t.shadow)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    for (n, (i, c)) in s
        .drafts
        .current
        .comments
        .iter()
        .enumerate()
        .filter(|(_, c)| c.group() == g.kind)
        .enumerate()
    {
        let name = if g.kind == 1 {
            format!("Quote {}", n + 1)
        } else {
            c.label.clone()
        };
        let edit = g.edit.as_ref().filter(|(index, _)| *index == i);
        let (action, icon, remove) = if edit.is_some() {
            ("Save comment on", &glyph::Tick02, "Cancel editing")
        } else {
            ("Edit comment on", &glyph::PencilEdit02, "Remove")
        };
        let header = row()
            .w_full()
            .center_y()
            .pl(12.)
            .pr(8.)
            .py(6.)
            .gap(4.)
            .fill(t.hover)
            .child(label(&name, 11., 400., t.secondary).w(0.).grow(1.))
            .child(
                t.icon(&format!("review-{i}"), &format!("{action} {name}"), icon)
                    .size(24., 24.)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        let Some(g) = &mut s.drafts.review_group else {
                            return;
                        };
                        if g.edit.as_ref().is_some_and(|(index, _)| *index == i) {
                            return s.save_entry(tx);
                        }
                        if let Some(c) = s.drafts.current.comments.get(i) {
                            g.edit = Some((i, TextEdit::new(&c.text)));
                            g.error = None;
                            tx.focus_when_shown("context-editor", false)
                        }
                    }),
            )
            .child(
                t.icon(
                    &format!("remove-comment-{i}"),
                    &format!("{remove} {name}"),
                    &glyph::Cancel01,
                )
                .size(24., 24.)
                .on_press(move |s: &mut State, tx: &mut Tx| s.remove_entry(i, tx)),
            );
        let mut content = col().w_full().px(12.).py(10.).gap(8.);
        if !c.quote.is_empty() {
            let mono = g.kind != 1 && c.location.as_ref().is_none_or(|l| l.source_quote.is_none());
            let style = if mono {
                TextStyle::new(12., 400.).mono().lh(18.)
            } else {
                TextStyle::new(13., 400.).lh(19.5)
            };
            content = content.child(
                row()
                    .key("quote")
                    .w_full()
                    .gap(10.)
                    .child(el().w(2.).fill(t.border))
                    .child(
                        col()
                            .w(0.)
                            .grow(1.)
                            .max_h(120.)
                            .scroll(ScrollSpec {
                                stick_bottom: false,
                            })
                            .child(
                                text(c.quote.clone())
                                    .w_full()
                                    .font(style)
                                    .color(t.secondary)
                                    .wrap_anywhere()
                                    .selectable(true),
                            ),
                    ),
            );
        }
        if let Some((_, editor)) = edit {
            content = content.child(
                text_input(editor, TextStyle::new(13., 400.).lh(19.5))
                    .key("context-editor")
                    .label(format!("Comment on {name}"))
                    .placeholder("Add a comment…", t.muted)
                    .color(t.ink)
                    .w_full()
                    .px(8.)
                    .py(6.)
                    .fill(t.surface)
                    .border(1., t.border)
                    .radius(6.)
                    .min_h(54.)
                    .max_h(160.)
                    .wrap()
                    .input_budget(rune::InputBudget::utf16(8000))
                    .on_input_key(State::review_group_key)
                    .on_submit(State::save_entry)
                    .on_edit_opt(|s: &mut State| {
                        Some(&mut s.drafts.review_group.as_mut()?.edit.as_mut()?.1)
                    }),
            );
            if let Some(e) = &g.error {
                content = content.child(label(e, 12., 400., t.error).key("error").wrap_anywhere())
            }
        } else if !c.text.is_empty() {
            content = content.child(
                col()
                    .key("note")
                    .w_full()
                    .max_h(120.)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(
                        text(c.text.clone())
                            .font(TextStyle::new(13., 400.).lh(19.5))
                            .color(t.ink)
                            .w_full()
                            .wrap_anywhere()
                            .selectable(true),
                    ),
            )
        }
        card = card.child(
            col()
                .key(format!("entry-{i}"))
                .w_full()
                .child(header)
                .child(content),
        );
    }
    root.child(
        el().key("comments-backdrop")
            .absolute(0., 0.)
            .w_full()
            .h_full()
            .on_press(State::close_review_group),
    )
    .child(card.anchored_fit(
        format!("reviews-{}", g.kind),
        rune::Side::Top,
        rune::Align::Start,
        6.,
    ))
}
