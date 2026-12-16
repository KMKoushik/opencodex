use super::*;
use rune::{Key, KeyEvent, Tx, el};

impl Panel {
    pub fn showing_source(&self, id: &str) -> bool {
        matches!(&self.page,Some(Page::Source(key,_)) if key==id)
    }
}
impl State {
    pub fn refresh_canvas_panel(&mut self, list: bool, source: bool) {
        let Some(page) = self.panel.page.as_ref() else {
            return;
        };
        if !(list && page == &Page::Canvases || source && matches!(page, Page::Source(_, _))) {
            return;
        }
        let page = page.clone();
        let id = self.drafts.key.clone();
        self.latest(
            |s| &s.panel_read,
            move |api| read(api, page, id),
            |s, result| {
                s.panel.revision += 1;
                s.panel.data = Some(result);
            },
        );
    }
    pub fn reset_canvas_tabs(&mut self) {
        self.panel.canvas_tabs.clear();
        self.panel.deleting = false;
    }
    pub fn canvas_key(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        if self.panel.remove_canvas.is_some() {
            if e.key == Key::Escape && !self.panel.deleting {
                self.panel.remove_canvas = None
            }
            return true;
        }
        if !matches!(self.panel.page, Some(Page::Canvases | Page::Canvas(..))) {
            return false;
        }
        let tabs = &self.panel.canvas_tabs;
        if e.key == Key::Escape
            && let Some(b) = &mut self.browser
            && b.annotating
        {
            b.annotate(self.wake.clone());
            return true;
        }
        if let Some(index) = tx
            .focused()
            .and_then(|k| k.strip_prefix("canvas-tab-"))
            .and_then(|s| s.parse::<usize>().ok())
            && index < tabs.len()
        {
            let next = match e.key {
                Key::Left => (index + tabs.len() - 1) % tabs.len(),
                Key::Right => (index + 1) % tabs.len(),
                _ => return false,
            };
            let (id, title) = tabs[next].clone();
            self.show(Page::Canvas(id, title));
            tx.focus_when_shown(format!("canvas-tab-{next}"), false);
            return true;
        }
        if e.key == Key::Command('w')
            && let Some(Page::Canvas(id, _)) = &self.panel.page
        {
            self.close_canvas(&id.clone());
            return true;
        }
        false
    }
    fn close_canvas(&mut self, id: &str) {
        let tabs = &mut self.panel.canvas_tabs;
        let Some(index) = tabs.iter().position(|v| v.0 == id) else {
            return;
        };
        tabs.remove(index);
        self.panel.layouts.dirty = true;
        if matches!(&self.panel.page,Some(Page::Canvas(key,_)) if key==id) {
            let page = tabs
                .get(index.min(tabs.len().saturating_sub(1)))
                .map(|(id, title)| Page::Canvas(id.clone(), title.clone()))
                .unwrap_or(Page::Canvases);
            self.show(page)
        }
    }
    fn delete_canvas(&mut self) {
        if self.panel.deleting {
            return;
        }
        let Some((id, _)) = self.panel.remove_canvas.clone() else {
            return;
        };
        let path = format!("/canvases/{id}");
        let generation = self.generation;
        self.panel.deleting = true;
        self.request(
            move |api| api.delete(&path),
            move |s, result| {
                if generation != s.generation {
                    return;
                }
                s.panel.deleting = false;
                match result {
                    Ok(_) => {
                        s.close_canvas(&id);
                        if s.panel.page == Some(Page::Canvases) {
                            s.show(Page::Canvases)
                        }
                    }
                    Err(error) => s.panel.notice = Some(error),
                }
            },
        )
    }
}
pub fn delete_dialog(s: &State, t: Theme) -> Option<El> {
    let (_, title) = s.panel.remove_canvas.as_ref()?;
    let mut dialog=col().w(440.).padding(20.).radius(16.).gap(12.).fill(t.elevated).border(1.,t.border)
        .child(row().center_y().w_full().child(label("Delete canvas?",16.,600.,t.ink)).child(spacer())
            .child(t.icon("close-delete","Close",&glyph::Cancel01).disabled(s.panel.deleting).on_press(|s:&mut State|s.panel.remove_canvas=None)))
        .child(text(format!("“{title}” and its data files will be deleted. Links to it in chats will stop working.")).font(TextStyle::new(14.,400.).lh(20.)).color(t.secondary).w_full().wrap());
    if let Some(error) = &s.panel.notice {
        dialog = dialog.child(label(error, 13., 400., t.error).wrap())
    }
    let actions = row()
        .w_full()
        .gap(8.)
        .child(spacer())
        .child(
            t.button("cancel-delete", "Cancel")
                .disabled(s.panel.deleting)
                .fill(t.hover)
                .child(label("Cancel", 13., 500., t.ink))
                .on_press(|s: &mut State| s.panel.remove_canvas = None),
        )
        .child(
            t.button("confirm-delete", "Delete")
                .disabled(s.panel.deleting)
                .fill(t.ink)
                .child(label(
                    if s.panel.deleting {
                        "Deleting…"
                    } else {
                        "Delete"
                    },
                    13.,
                    500.,
                    t.surface,
                ))
                .on_press(State::delete_canvas),
        );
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
                    .fill(rune::Color::srgb(0).alpha(0.58))
                    .on_press(|s: &mut State| {
                        if !s.panel.deleting {
                            s.panel.remove_canvas = None
                        }
                    }),
            )
            .child(dialog.child(actions)),
    )
}
fn entry(s: &State, t: Theme, i: usize) -> El {
    let Some(Ok(Content::List(items))) = &s.panel.data else {
        return el();
    };
    let link = &items[i];
    let Target::Page(Page::Canvas(id, name)) = &link.target else {
        return el();
    };
    let page = Page::Canvas(id.clone(), name.clone());
    let target = (id.clone(), name.clone());
    row()
        .w_full()
        .h(52.)
        .radius(8.)
        .center_y()
        .pr(6.)
        .hover_group()
        .hover_fill(t.hover)
        .child(
            t.button(&format!("open-canvas-{i}"), name)
                .w(0.)
                .grow(1.)
                .h(52.)
                .gap(10.)
                .px(10.)
                .child(symbol(&glyph::DashboardSquare02, 16., t.secondary))
                .child(
                    col()
                        .w(0.)
                        .grow(1.)
                        .gap(3.)
                        .child(label(name, 12., 400., t.ink))
                        .child(label(&link.note, 12., 400., t.muted)),
                )
                .on_press(move |s: &mut State| s.show(page.clone())),
        )
        .child(
            t.icon(
                &format!("delete-canvas-{i}"),
                &format!("Delete {name}"),
                &glyph::Delete02,
            )
            .group_opacity(0., 1.)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.panel.notice = None;
                s.panel.remove_canvas = Some(target.clone());
                tx.focus_when_shown("cancel-delete", false)
            }),
        )
}
pub fn view(s: &State, t: Theme, width: f32, inset: f32) -> El {
    let mut tabs = row().gap(4.).center_y();
    let page = &s.panel.page;
    for (i, (id, name)) in s.panel.canvas_tabs.iter().enumerate() {
        let selected = matches!(page,Some(Page::Canvas(key,_)) if key==id);
        let mut tab = row().h(28.).center_y().radius(7.);
        if selected {
            tab = tab.fill(t.hover)
        }
        let target = Page::Canvas(id.clone(), name.clone());
        let close = id.clone();
        tabs = tabs.child(
            tab.child(
                t.button(&format!("canvas-tab-{i}"), name)
                    .h(28.)
                    .gap(6.)
                    .child(symbol(&glyph::DashboardSquare02, 14., t.secondary))
                    .child(
                        label(name, 12., 400., if selected { t.ink } else { t.secondary })
                            .max_w(150.),
                    )
                    .on_press(move |s: &mut State| {
                        if !selected {
                            s.show(target.clone())
                        }
                    }),
            )
            .child(
                t.icon(
                    &format!("close-canvas-{i}"),
                    &format!("Close {name}"),
                    &glyph::Cancel01,
                )
                .size(22., 24.)
                .on_press(move |s: &mut State| s.close_canvas(&close)),
            ),
        )
    }
    let mut bar = row()
        .w_full()
        .h(39.)
        .center_y()
        .px(10.)
        .pl(inset + 12.)
        .window_drag()
        .gap(6.)
        .child(
            el().key("canvas-tabs")
                .w(0.)
                .grow(1.)
                .scroll_x()
                .child(tabs),
        );
    if let Some(Page::Canvas(id, title)) = page {
        let active = s.browser.as_ref().is_some_and(|b| b.annotating);
        bar = bar
            .child(action(
                t,
                "source",
                "Source",
                Page::Source(id.clone(), title.clone()),
            ))
            .child(
                t.icon(
                    "canvas-comment",
                    if active {
                        "Cancel comment"
                    } else {
                        "Comment on canvas"
                    },
                    &glyph::CommentAdd01,
                )
                .disabled(s.browser.is_none())
                .on_press(|s: &mut State| {
                    if let Some(b) = &mut s.browser {
                        b.annotate(s.wake.clone())
                    }
                }),
            )
    }
    bar = bar
        .child(
            t.icon("canvas-add", "Canvases in this chat", &glyph::Add01)
                .on_press(|s: &mut State| s.show(Page::Canvases)),
        )
        .child(
            t.icon(
                "expand-canvas",
                "Toggle expanded workspace",
                if s.panel.expanded() {
                    &glyph::MinimizeScreen
                } else {
                    &glyph::MaximizeScreen
                },
            )
            .on_press(|s: &mut State| s.panel.files.expanded_panel = !s.panel.files.expanded_panel),
        )
        .child(
            t.icon("close", "Close workspace panel", &glyph::Cancel01)
                .on_press(State::close_panel),
        );
    let out = col()
        .w(width)
        .h_full()
        .fill(t.surface)
        .border(1., t.border)
        .child(bar)
        .child(el().h(1.).w_full().fill(t.border));
    if s.browser.is_some() {
        return out.child(crate::browser::view(s, t));
    }
    let count = match &s.panel.data {
        Some(Ok(Content::List(items))) => items.len(),
        Some(Err(e)) => {
            return out
                .child(label(e, 13., 400., t.error).wrap().padding(12.))
                .child(
                    t.button("retry-canvas", "Retry")
                        .child(label("Retry", 13., 500., t.ink))
                        .on_press(State::reload_file),
                );
        }
        _ => return out.child(label("Loading canvases…", 13., 400., t.muted).padding(12.)),
    };
    if count == 0 {
        return out.child(col().w_full().grow(1.).center().gap(10.).px(16.)
        .child(symbol(&glyph::DashboardSquare02,28.,t.muted)).child(label("No canvases in this chat",14.,600.,t.ink))
        .child(label("Ask the agent for a dashboard, chart, diagram, or report and it can make one.",12.,400.,t.secondary).wrap()));
    }
    out.child(
        col()
            .key("canvas-list")
            .w_full()
            .h(0.)
            .grow(1.)
            .padding(8.)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(
                col()
                    .w_full()
                    .growth(GrowthSpec::default())
                    .virtual_rows(
                        count,
                        52.,
                        |_: &State, i| format!("item-{i}").into(),
                        move |s: &State, i| entry(s, t, i),
                    )
                    .virtual_rows_version(s.panel.revision),
            ),
    )
}
