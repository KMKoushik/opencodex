use super::*;
use rune::Key;
use std::path::Path;

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Choice {
    branch: Option<String>,
}
#[derive(Default)]
pub struct Checkout {
    bounds: [f32; 4],
    pub read: rune::Latest<crate::Update>,
    pub branches: rune::Latest<crate::Update>,
    pub removed: bool,
    checked: bool,
    local: bool,
    current: Option<String>,
    mode_open: bool,
    search: Option<TextEdit>,
    items: Vec<String>,
    index: usize,
    error: Option<String>,
    pending: bool,
}
impl State {
    pub fn checkout_changed(&mut self, project: Option<&str>) {
        if project.is_none_or(|id| {
            self.sidebar
                .projects
                .get(self.project)
                .is_some_and(|p| p.id == id)
        }) {
            self.drafts.checkout.checked = false;
            self.check_checkout()
        }
    }
    pub fn check_checkout(&mut self) {
        let Some(p) = self.sidebar.projects.get(self.project) else {
            return;
        };
        if self.drafts.checkout.checked || p.vcs.is_none() {
            return;
        }
        let Some(dir) = self.directory().map(str::to_owned) else {
            return;
        };
        let local = Path::new(&dir).starts_with(&p.canonical);
        if local && self.thread.is_some() && !self.chat.empty() {
            return;
        }
        let project = p.id.clone();
        self.drafts.checkout.checked = true;
        self.drafts.checkout.local = local;
        self.latest(
            |s| &s.drafts.checkout.read,
            move |api| {
                if local {
                    let vcs: Value = api.get("/workspace/vcs", &[("directory", &dir)])?;
                    Ok((
                        false,
                        Some(
                            vcs["info"]["branch"]["current"]
                                .as_str()
                                .unwrap_or("Detached HEAD")
                                .to_owned(),
                        ),
                    ))
                } else {
                    let trees: Vec<Value> =
                        api.get(&format!("/projects/{project}/worktrees"), &[])?;
                    let exists = trees.iter().any(|v| {
                        v["directory"]
                            .as_str()
                            .is_some_and(|path| Path::new(&dir).starts_with(path))
                    });
                    Ok((!exists, None))
                }
            },
            |s, res| match res {
                Ok((removed, branch)) => {
                    s.drafts.checkout.removed = removed;
                    s.drafts.checkout.current = branch
                }
                Err(e) => s.drafts.checkout.error = Some(e),
            },
        )
    }
    pub(super) fn start_prompt(&mut self, id: String, mut capture: Capture) {
        let Some(draft) = self.drafts.existing(&id) else {
            return;
        };
        let Some(choice) = draft.checkout.clone() else {
            return self.admit(id, capture);
        };
        let mut body = json!({});
        if let Some(branch) = choice.branch {
            body["branch"] = json!(branch)
        }
        let path = format!("/sessions/{id}/worktree");
        self.request(
            move |api| {
                capture.resolve(api)?;
                Ok((thread_info(api.post(&path, body)?)?, capture))
            },
            move |s, result| {
                let Some(draft) = s.drafts.existing(&id) else {
                    return;
                };
                match result {
                    Ok((thread, capture)) => {
                        draft.checkout = None;
                        if let Some(i) = s
                            .sidebar
                            .projects
                            .iter()
                            .position(|p| p.id == thread.project_id)
                        {
                            s.sidebar.upsert(i, thread.clone());
                        }
                        if s.drafts.key == id {
                            s.thread = Some(thread);
                            s.navigate()
                        }
                        s.admit(id, capture)
                    }
                    Err(error) => {
                        draft.sending = false;
                        draft.error = Some(error)
                    }
                }
            },
        )
    }
    fn search_branches(&mut self, _: &mut Tx) {
        let c = &mut self.drafts.checkout;
        let Some(input) = &c.search else { return };
        let search = input.text.trim().to_string();
        c.index = 0;
        c.error = None;
        c.pending = true;
        let dir = self.sidebar.projects[self.project].canonical.clone();
        self.latest(
            |s| &s.drafts.checkout.branches,
            move |api| {
                api.get::<Vec<String>>(
                    "/workspace/branches",
                    &[("directory", &dir), ("search", &search)],
                )
            },
            |s, result| {
                let c = &mut s.drafts.checkout;
                c.pending = false;
                match result {
                    Ok(mut items) => {
                        items.truncate(100);
                        c.items = items
                    }
                    Err(e) => {
                        c.error = Some(e);
                        c.items.clear()
                    }
                }
            },
        )
    }
    fn choose_branch(&mut self, index: usize) {
        let c = &mut self.drafts.checkout;
        if c.pending {
            return;
        }
        let Some(branch) = c.items.get(index) else {
            return;
        };
        let branch = (Some(branch) != c.current.as_ref()).then(|| branch.clone());
        self.drafts.current.checkout = Some(Choice { branch });
        self.drafts.current.revision += 1;
        c.search = None
    }
    pub(super) fn checkout_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        let c = &mut self.drafts.checkout;
        if !c.mode_open && c.search.is_none() {
            return false;
        }
        match e.key {
            Key::Escape => {
                c.mode_open = false;
                c.search = None;
                c.branches.cancel()
            }
            Key::Down | Key::Up => {
                let count = if c.mode_open { 2 } else { c.items.len().max(1) };
                c.index = (c.index + if e.key == Key::Down { 1 } else { count - 1 }) % count;
                tx.scroll_into_view(format!("branch-{}", c.index));
            }
            Key::Enter => {
                let i = c.index;
                if c.mode_open {
                    self.set_checkout(i == 1)
                } else {
                    self.choose_branch(i)
                }
            }
            _ => return false,
        }
        true
    }
    fn set_checkout(&mut self, tree: bool) {
        self.drafts.checkout.mode_open = false;
        if tree {
            self.drafts.current.checkout.get_or_insert_default();
        } else {
            self.drafts.current.checkout = None
        }
        self.drafts.current.revision += 1;
    }
}
pub(super) fn bar(s: &State, t: Theme, width: f32) -> Option<El> {
    let c = &s.drafts.checkout;
    if !c.local || s.thread.is_some() && !s.chat.empty() {
        return None;
    }
    let d = &s.drafts.current;
    let tree = d.checkout.is_some();
    let name = if tree { "New worktree" } else { "Local" };
    let mut out = row()
        .key("workspace-bar")
        .on_layout_tx(|s: &mut State, rect, _| s.drafts.checkout.bounds = rect)
        .h(30.)
        .w(width)
        .px(6.)
        .center_y()
        .gap(2.)
        .child(
            t.button("checkout", "Where this chat works")
                .h(28.)
                .px(8.)
                .gap(6.)
                .child(symbol(
                    if tree {
                        &glyph::FolderGit2
                    } else {
                        &glyph::Folder01
                    },
                    14.,
                    t.secondary,
                ))
                .child(label(name, 12.5, 500., t.secondary))
                .child(symbol(&glyph::ArrowDown01, 13., t.muted))
                .on_press(|s: &mut State| {
                    if s.drafts.current.sending {
                        return;
                    }
                    let c = &mut s.drafts.checkout;
                    c.index = s.drafts.current.checkout.is_some() as usize;
                    c.mode_open = !c.mode_open;
                    c.search = None;
                    s.drafts.menu = None
                }),
        );
    if let Some(choice) = &d.checkout {
        let branch = choice
            .branch
            .as_ref()
            .or(c.current.as_ref())
            .map_or("HEAD", String::as_str);
        out = out.child(
            t.button("branch-picker", &format!("Start from branch {branch}"))
                .h(28.)
                .px(8.)
                .gap(6.)
                .max_w(260.)
                .shrink()
                .child(symbol(&glyph::GitBranch, 14., t.secondary))
                .child(label(&format!("From {branch}"), 12.5, 500., t.secondary).shrink())
                .child(symbol(&glyph::ArrowDown01, 13., t.muted))
                .on_press(|s: &mut State, tx: &mut Tx| {
                    if s.drafts.current.sending {
                        return;
                    }
                    let c = &mut s.drafts.checkout;
                    c.mode_open = false;
                    if c.search.take().is_none() {
                        c.search = Some(TextEdit::default());
                        tx.focus_when_shown("branch-search", false);
                        s.search_branches(tx)
                    }
                }),
        );
        if d.sending {
            out = out.child(label("Creating worktree…", 12., 400., t.muted))
        }
    } else if let Some(branch) = &c.current {
        out = out.child(
            row()
                .center_y()
                .gap(6.)
                .px(8.)
                .child(symbol(&glyph::GitBranch, 14., t.muted))
                .child(label(branch, 12.5, 500., t.muted)),
        )
    }
    Some(out)
}
pub fn overlay(s: &State, t: Theme, root: El) -> El {
    let c = &s.drafts.checkout;
    if !c.mode_open && c.search.is_none() {
        return root;
    }
    let d = &s.drafts.current;
    let tree = d.checkout.is_some();
    let [x, y, width, _] = c.bounds;
    let w = 300f32.min(width);
    let h = if c.mode_open {
        114.
    } else {
        53. + 32. * c.items.len().clamp(1, 7) as f32
    };
    let mut panel = col()
        .key("checkout-menu")
        .absolute(
            x + (if c.mode_open { 6f32 } else { 146f32 }).min(width - w),
            (y - h - 3.).max(4.),
        )
        .w(w)
        .h(h)
        .padding(6.)
        .fill(t.elevated)
        .border(1., t.border)
        .radius(10.)
        .shadow(5., 16., t.shadow);
    if let Some(input) = &c.search {
        panel = panel.child(
            row()
                .h(40.)
                .gap(6.)
                .px(8.)
                .center_y()
                .w_full()
                .child(symbol(&glyph::Search01, 14., t.muted))
                .child(
                    text_input(input, TextStyle::new(13., 400.))
                        .key("branch-search")
                        .placeholder("Search branches", t.muted)
                        .w(0.)
                        .grow(1.)
                        .color(t.ink)
                        .on_edit(|s: &mut State| s.drafts.checkout.search.as_mut().unwrap())
                        .on_input_change(State::search_branches)
                        .on_submit(|s: &mut State, _| s.choose_branch(s.drafts.checkout.index)),
                ),
        );
        let mut rows = col()
            .key("branch-list")
            .w_full()
            .grow(1.)
            .h(0.)
            .scroll(ScrollSpec {
                stick_bottom: false,
            });
        if c.items.is_empty() {
            rows = rows.child(
                label(
                    c.error.as_deref().unwrap_or(if c.pending {
                        "Searching…"
                    } else {
                        "No branches found"
                    }),
                    12.,
                    400.,
                    t.muted,
                )
                .padding(6.),
            )
        }
        for (i, branch) in c.items.iter().enumerate() {
            let mut b = t
                .button(&format!("branch-{i}"), branch)
                .h(32.)
                .w_full()
                .child(label(branch, 13., 400., t.ink).shrink());
            if c.index == i {
                b = b.fill(t.hover)
            }
            if c.current.as_ref() == Some(branch) {
                b = b.child(label("current", 11.5, 400., t.muted))
            }
            if d.checkout
                .as_ref()
                .and_then(|v| v.branch.as_ref())
                .or(c.current.as_ref())
                == Some(branch)
            {
                b = b
                    .child(spacer())
                    .child(symbol(&glyph::Tick02, 14., t.secondary))
            }
            rows = rows.child(b.on_press(move |s: &mut State| s.choose_branch(i)))
        }
        panel = panel.child(rows)
    } else {
        for (i, (name, note, icon)) in [
            ("Local", "Work in your project folder", &glyph::Folder01),
            (
                "New worktree",
                "Isolated checkout. Local changes stay put.",
                &glyph::FolderGit2,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let mut b = t
                .button(&format!("mode-{i}"), name)
                .w_full()
                .h(51.)
                .child(symbol(icon, 16., t.secondary))
                .child(
                    col()
                        .gap(2.)
                        .shrink()
                        .child(label(name, 13., 450., t.ink))
                        .child(label(note, 11.5, 400., t.muted)),
                );
            if c.index == i {
                b = b.fill(t.hover)
            }
            if tree == (i == 1) {
                b = b
                    .child(spacer())
                    .child(symbol(&glyph::Tick02, 14., t.secondary))
            }
            panel = panel.child(b.on_press(move |s: &mut State| s.set_checkout(i == 1)))
        }
    }
    root.child(
        rune::el()
            .absolute(0., 0.)
            .w_full()
            .h_full()
            .on_press(|s: &mut State| {
                let c = &mut s.drafts.checkout;
                c.mode_open = false;
                c.search = None;
                c.branches.cancel();
            }),
    )
    .child(panel)
}
