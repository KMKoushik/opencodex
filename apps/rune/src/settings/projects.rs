use super::*;
use base64::prelude::*;
pub const COLORS: [(&str, u32); 6] = [
    ("gray", 0x5e5e5e),
    ("blue", 0x356fcd),
    ("green", 0x2f7555),
    ("orange", 0xb96738),
    ("pink", 0xb24287),
    ("purple", 0x674ac2),
];
#[derive(Default)]
pub(super) struct Projects {
    search: TextEdit,
    menu: Option<usize>,
    edit: Option<usize>,
    trees: Option<usize>,
    paths: Option<Vec<String>>,
    remove: Option<usize>,
    name: TextEdit,
    url: TextEdit,
    icon: String,
    preview: Option<rune::Pixels>,
    color: String,
}
impl Projects {
    pub(super) fn dialog_open(&self) -> bool {
        self.edit.is_some() || self.trees.is_some()
    }
    pub fn dismiss(&mut self) -> bool {
        self.edit.take().is_some() || self.trees.take().is_some() || self.menu.take().is_some()
    }
}
impl State {
    fn project_action(&mut self, i: usize, key: &str, tx: &mut Tx) {
        self.settings.projects.menu = None;
        let p = &self.sidebar.projects[i];
        if matches!(key, "instructions" | "edit") && p.id.is_empty() {
            if self.settings.busy {
                return;
            }
            self.settings.busy = true;
            self.settings.error = None;
            let version = self.settings.version;
            let directory = p.canonical.clone();
            let edit = key == "edit";
            if edit {
                tx.focus_when_shown("project-name", false)
            }
            self.request(
                move |api| {
                    serde_json::from_value(api.post("/projects", json!({"directory":directory}))?)
                        .map_err(|e| e.to_string())
                },
                move |s, r| {
                    if s.settings.version != version {
                        return;
                    }
                    s.settings.busy = false;
                    match r {
                        Ok(project) => {
                            let index = s.register_project(project);
                            if edit {
                                s.edit_project(index)
                            } else {
                                s.instructions(Some(index))
                            }
                        }
                        Err(e) => s.settings.error = Some(e),
                    }
                },
            );
            return;
        }
        match key {
            "open" => {
                self.new_thread(i);
            }
            "copy" => tx.copy(p.canonical.clone()),
            "close" => self.close_project(i),
            "instructions" => self.instructions(Some(i)),
            "trees" => self.trees(i, None),
            "edit" => {
                self.edit_project(i);
                tx.focus_when_shown("project-name", false)
            }
            _ => {}
        }
    }
    fn edit_project(&mut self, i: usize) {
        let p = &self.sidebar.projects[i];
        let q = &mut self.settings.projects;
        q.edit = Some(i);
        q.name = TextEdit::new(p.title());
        let value = p.icon["override"].as_str().unwrap_or_default();
        q.icon = value.into();
        q.preview = None;
        q.url = TextEdit::new(if value.starts_with("http") { value } else { "" });
        q.color = p.icon["color"].as_str().unwrap_or_default().into();
        self.settings.error = None;
    }
    fn trees(&mut self, i: usize, remove: Option<String>) {
        if self.settings.busy {
            return;
        }
        let p = &self.sidebar.projects[i];
        let path = format!("/projects/{}/worktrees", p.id);
        let root = p.canonical.clone();
        self.settings.projects.trees = Some(i);
        self.settings.projects.remove = None;
        self.settings.projects.paths = None;
        let version = self.settings.version;
        self.settings.busy = true;
        self.settings.error = None;
        self.request(
            move |api| {
                if let Some(dir) = remove {
                    api.delete(&format!("{path}?{}", crate::terminal::query(&dir)))?;
                }
                let list: Vec<Value> = api.get(&path, &[])?;
                Ok(list
                    .iter()
                    .filter(|v| v["strategy"] == "git" && v["directory"] != root)
                    .filter_map(|v| v["directory"].as_str().map(str::to_owned))
                    .collect())
            },
            move |s, r| {
                if version != s.settings.version {
                    return;
                }
                s.settings.busy = false;
                match r {
                    Ok(paths) => s.settings.projects.paths = Some(paths),
                    Err(e) => s.settings.error = Some(e),
                }
            },
        )
    }
    fn save_project(&mut self) {
        let q = &self.settings.projects;
        let Some(i) = q.edit else { return };
        if self.settings.busy {
            return;
        }
        let p = &self.sidebar.projects[i];
        let path = format!("/projects/{}", p.id);
        let mut input = json!({"name":q.name.text.trim()});
        if p.icon["color"].as_str().unwrap_or_default() != q.color
            || p.icon["override"].as_str().unwrap_or_default() != q.icon
        {
            input["icon"] = json!({"color":q.color,"override":q.icon});
        }
        self.settings.busy = true;
        let version = self.settings.version;
        self.request(
            move |api| serde_json::from_value(api.patch(&path, input)?).map_err(|e| e.to_string()),
            move |s, r| {
                if version == s.settings.version {
                    s.settings.busy = false
                }
                match r {
                    Ok(project) => {
                        s.sidebar.replace_project(i, project);
                        if version == s.settings.version {
                            s.settings.projects.edit = None;
                            s.settings.error = None
                        }
                    }
                    Err(e) if version == s.settings.version => s.settings.error = Some(e),
                    _ => {}
                }
            },
        )
    }
    fn clear_project_icon(&mut self) {
        let q = &mut self.settings.projects;
        q.icon.clear();
        q.preview = None;
        q.url = Default::default();
        self.settings.error = None;
    }
    fn remote_icon(&mut self, favicon: bool) {
        let raw = self.settings.projects.url.text.trim();
        if raw.is_empty() || self.settings.busy {
            return;
        }
        let Ok(mut url) = url::Url::parse(raw) else {
            self.settings.error = Some("Enter a full URL, including https://.".into());
            return;
        };
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            self.settings.error =
                Some("Use an HTTP or HTTPS URL without embedded credentials.".into());
            return;
        }
        if favicon {
            url.set_path("/favicon.ico");
            url.set_query(None);
            url.set_fragment(None)
        }
        if url.as_str().len() > 4096 {
            self.settings.error = Some("Use a URL shorter than 4,096 characters.".into());
            return;
        }
        let version = self.settings.version;
        self.settings.busy = true;
        self.settings.error = None;
        let error = if favicon {
            "No favicon could be loaded at /favicon.ico. Try a direct image URL or upload an icon."
        } else {
            "The image could not be loaded. Check the URL or upload an icon."
        };
        self.work(
            move || {
                let pixels = crate::sidebar::projects::bitmap(url.as_str()).ok_or(error)?;
                Ok((url.to_string(), pixels))
            },
            move |s, r| {
                if s.settings.version != version {
                    return;
                }
                s.settings.busy = false;
                match r {
                    Ok((icon, pixels)) => {
                        s.settings.projects.icon = icon;
                        s.settings.projects.preview = Some(pixels);
                    }
                    Err(e) => s.settings.error = Some(e),
                }
            },
        )
    }
    fn upload_icon(&mut self, paths: &[std::path::PathBuf], _: &mut Tx) {
        let Some(path) = paths.first().cloned() else {
            return;
        };
        let version = self.settings.version;
        let project = self.settings.projects.edit;
        if self.settings.busy || project.is_none() {
            return;
        }
        self.settings.busy = true;
        self.work(
            move || {
                use std::io::Read;
                let mut bytes = vec![];
                std::fs::File::open(path)
                    .and_then(|f| f.take(10_485_761).read_to_end(&mut bytes))
                    .map_err(|e| e.to_string())?;
                if bytes.len() > 10_485_760 {
                    return Err("Choose an image up to 10 MiB.".into());
                }
                if !(bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                    || bytes.starts_with(b"\xff\xd8\xff")
                    || bytes.starts_with(b"GIF87a")
                    || bytes.starts_with(b"GIF89a")
                    || bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
                {
                    return Err("Choose a PNG, JPEG, WebP, or GIF image.".into());
                }
                let rgba = rune::raster_rgba_cover(&bytes, 128, Default::default())
                    .map_err(|e| e.to_string())?;
                let png = rune::encode_png_rgba8(128, 128, &rgba).map_err(|e| e.to_string())?;
                Ok((
                    format!("data:image/png;base64,{}", BASE64_STANDARD.encode(png)),
                    rune::Pixels::from_rgba(128, 128, rgba),
                ))
            },
            move |s, r| {
                if version != s.settings.version {
                    return;
                }
                s.settings.busy = false;
                if project != s.settings.projects.edit {
                    return;
                }
                match r {
                    Ok((uri, pixels)) => {
                        s.settings.projects.icon = uri;
                        s.settings.projects.preview = Some(pixels);
                        s.settings.projects.url = Default::default();
                        s.settings.error = None
                    }
                    Err(e) => s.settings.error = Some(e),
                }
            },
        )
    }
}
pub(super) fn overlay(s: &State, t: Theme, h: f32) -> Option<El> {
    let q = &s.settings.projects;
    let mut out = if let Some(i) = q.edit {
        let p = &s.sidebar.projects[i];
        let title = if q.name.text.trim().is_empty() {
            p.title()
        } else {
            q.name.text.trim()
        };
        let (color, fill) = COLORS
            .into_iter()
            .find(|(id, _)| *id == q.color)
            .unwrap_or(COLORS[0]);
        let preview = if let Some(pixels) = &q.preview {
            rune::el()
                .size(48., 48.)
                .radius(10.)
                .pixels_fit(pixels, rune::SurfaceFit::Fill)
        } else if !q.icon.is_empty()
            || q.color.is_empty() && p.icon["url"].is_string() && p.icon["override"].is_null()
        {
            s.sidebar.icon(i, t, 48.)
        } else {
            crate::sidebar::Sidebar::initial(title, 48., rune::Color::srgb(fill))
        };
        let mut colors = row().w_full().gap(4.);
        for (name, c) in COLORS {
            let mut b = t
                .button(&format!("color-{name}"), name)
                .size(36., 36.)
                .px(0.)
                .center()
                .disabled(s.settings.busy)
                .child(crate::sidebar::Sidebar::initial(
                    title,
                    22.,
                    rune::Color::srgb(c),
                ));
            if name == color {
                b = b.fill(t.selected)
            }
            colors = colors.child(b.on_press(move |s: &mut State| {
                s.clear_project_icon();
                s.settings.projects.color = name.into()
            }))
        }
        let input = |edit: &TextEdit, key: &str| {
            text_input(edit, TextStyle::new(13., 400.))
                .key(key.to_owned())
                .label(key.to_owned())
                .w_full()
                .h(36.)
                .disabled(s.settings.busy)
                .px(10.)
                .color(t.ink)
                .fill(t.hover)
                .border(1., t.border)
                .radius(8.)
        };
        let enabled = !s.settings.busy && !q.url.text.trim().is_empty();
        dialog(t, "Edit project", h)
            .gap(15.)
            .max_w(440.)
            .key("project-editor")
            .scroll(rune::ScrollSpec {
                stick_bottom: false,
            })
            .on_drop_files(State::upload_icon)
            .child(label("Project name", 13., 500., t.ink))
            .child(
                input(&q.name, "project-name")
                    .input_budget(rune::InputBudget::utf16(256))
                    .on_submit(|s: &mut State, _| s.save_project())
                    .on_edit(|s: &mut State| &mut s.settings.projects.name),
            )
            .child(
                row()
                    .w_full()
                    .gap(12.)
                    .center_y()
                    .child(preview.key("project-icon-preview"))
                    .child(
                        col()
                            .items_start()
                            .w(0.)
                            .grow(1.)
                            .gap(4.)
                            .child(
                                button(t, "upload-icon", "Upload icon")
                                    .disabled(s.settings.busy)
                                    .on_press(|s: &mut State, tx: &mut Tx| {
                                        if s.headless {
                                            return;
                                        }
                                        tx.open_files(Default::default(), |s: &mut State, r, tx| {
                                            match r {
                                                Ok(Some(paths)) => s.upload_icon(&paths, tx),
                                                Err(e) => s.settings.error = Some(e.to_string()),
                                                _ => {}
                                            }
                                        })
                                    }),
                            )
                            .child(note(t, "Images are cropped to a square.")),
                    )
                    .child(if q.icon.is_empty() {
                        rune::el().key("no-icon")
                    } else {
                        t.button("remove-icon", "Remove icon")
                            .disabled(s.settings.busy)
                            .child(label("Remove icon", 13., 500., t.ink))
                            .on_press(State::clear_project_icon)
                    }),
            )
            .child(label("Website or icon URL", 13., 500., t.ink))
            .child(
                input(&q.url, "project-url")
                    .placeholder("https://example.com", t.muted)
                    .input_budget(rune::InputBudget::utf16(4096))
                    .on_edit(|s: &mut State| &mut s.settings.projects.url)
                    .on_input_change(|s: &mut State, _| s.settings.error = None)
                    .on_submit(|s: &mut State, _| s.remote_icon(true)),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.)
                    .child(
                        button(t, "favicon", "Use favicon")
                            .disabled(!enabled)
                            .opacity(if enabled { 1. } else { 0.45 })
                            .on_press(|s: &mut State| s.remote_icon(true)),
                    )
                    .child(
                        button(t, "icon-url", "Use image URL")
                            .disabled(!enabled)
                            .opacity(if enabled { 1. } else { 0.45 })
                            .on_press(|s: &mut State| s.remote_icon(false)),
                    ),
            )
            .child(note(
                t,
                "Favicon uses the site’s /favicon.ico. URL icons need an internet connection.",
            ))
            .child(label("Icon color", 13., 500., t.ink))
            .child(colors)
            .child(note(t, &s.sidebar.projects[i].canonical).wrap_anywhere())
    } else {
        let i = q.trees?;
        let mut d = dialog(t, &format!("Worktrees · {}",s.sidebar.projects[i].title()), h).max_w(440.).child(note(t,"Chats started in a new worktree get their own checkout. Removing one deletes it from disk, including uncommitted changes, and leaves chat history intact."));
        if let Some(paths) = &q.paths {
            if paths.is_empty() {
                d = d.child(note(
                    t,
                    "No worktrees yet. Choose “New worktree” below a new chat.",
                ))
            }
            for (n, path) in paths.iter().enumerate() {
                let dir = path.clone();
                let confirm = q.remove == Some(n);
                let display = path.replace('/', "/\u{200b}");
                d = d.child(setting(
                    t,
                    path.rsplit('/').next().unwrap_or(path),
                    &display,
                    button(
                        t,
                        &format!("remove-{n}"),
                        if confirm { "Confirm removal" } else { "Remove" },
                    )
                    .on_press(move |s: &mut State| {
                        if confirm {
                            s.trees(i, Some(dir.clone()))
                        } else {
                            s.settings.projects.remove = Some(n)
                        }
                    }),
                ))
            }
        } else if s.settings.busy {
            d = d.child(note(t, "Loading worktrees…"))
        }
        d
    };
    if let Some(e) = &s.settings.error {
        out = out.child(note(t, e).key("project-error").color(t.error))
    }
    let mut actions =
        row()
            .w_full()
            .gap(8.)
            .child(spacer())
            .child(
                button(t, "close-editor", "Cancel").on_press(|s: &mut State| {
                    if !s.settings.busy {
                        s.settings.projects.dismiss();
                        s.settings.error = None
                    }
                }),
            );
    if q.edit.is_some() {
        actions = actions.child(
            t.button("save-project", "Save")
                .disabled(s.settings.busy)
                .fill(t.ink)
                .hover_fill(t.ink)
                .child(label("Save", 13., 500., t.surface))
                .on_press(State::save_project),
        )
    }
    Some(out.child(actions))
}
pub(super) fn view(s: &State, t: Theme, out: El) -> El {
    let q = &s.settings.projects;
    let filter = q.search.text.to_lowercase();
    let out = out
        .child(
            row()
                .w_full()
                .center_y()
                .child(label(
                    "Manage projects and their settings.",
                    13.,
                    400.,
                    t.secondary,
                ))
                .child(spacer())
                .child(
                    t.button("add-project", "Add project")
                        .child(symbol(&glyph::PlusSign, 16., t.secondary))
                        .child(label("Add project", 13., 500., t.ink))
                        .on_press(State::add_folder),
                ),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .h(44.)
                .radius(8.)
                .px(14.)
                .gap(10.)
                .fill(t.elevated)
                .child(symbol(&glyph::Search01, 16., t.muted))
                .child(
                    text_input(&q.search, TextStyle::new(13., 400.))
                        .key("projects-search")
                        .label("Search projects")
                        .color(t.ink)
                        .placeholder("Search projects", t.muted)
                        .grow(1.)
                        .w(0.)
                        .on_edit(|s: &mut State| &mut s.settings.projects.search),
                ),
        );
    let mut list = group(t);
    for (i, p) in s.sidebar.projects.iter().enumerate() {
        if p.id.is_empty() && !s.sidebar.is_open(i) {
            continue;
        }
        if !filter.is_empty()
            && !p.title().to_lowercase().contains(&filter)
            && !p.canonical.to_lowercase().contains(&filter)
        {
            continue;
        }
        let name = p.title();
        list = list.child(
            row()
                .w_full()
                .h(56.)
                .px(12.)
                .center_y()
                .child(
                    t.button(&format!("open-{i}"), name)
                        .disabled(s.settings.busy)
                        .w(0.)
                        .grow(1.)
                        .child(s.sidebar.icon(i, t, 22.))
                        .child(label(name, 13., 500., t.ink))
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            s.project_action(i, "edit", tx)
                        }),
                )
                .child(
                    t.icon(
                        &format!("project-actions-{i}"),
                        &format!("Actions for {name}"),
                        &glyph::MoreHorizontal,
                    )
                    .on_press(move |s: &mut State| {
                        s.settings.projects.menu = if s.settings.projects.menu == Some(i) {
                            None
                        } else {
                            Some(i)
                        }
                    }),
                ),
        );
        if q.menu == Some(i) {
            let mut menu = group(t).padding(5.).w(210.);
            for (id, name) in [
                ("open", "Open project"),
                ("edit", "Edit project"),
                ("instructions", "Instructions"),
                ("trees", "Manage worktrees"),
                ("copy", "Copy path"),
                ("close", "Close project"),
            ] {
                if id == "close" && !s.sidebar.is_open(i) || id == "trees" && p.vcs.is_none() {
                    continue;
                }
                menu = menu.child(
                    t.button(&format!("project-{id}"), name)
                        .w_full()
                        .child(label(name, 13., 400., t.ink))
                        .on_press(move |s: &mut State, tx: &mut Tx| s.project_action(i, id, tx)),
                )
            }
            list = list.child(row().w_full().child(spacer()).child(menu))
        }
    }
    out.child(list)
}
