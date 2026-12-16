//! The project rail launches a directory in an installed app. Files are only
//! revealed, after resolving the local location through the gateway.
use super::*;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::NSString;
use rune::{Align, Key, Pixels, Side, Tx, el};
use std::{path::PathBuf, time::Instant};

const PROJECT: &str = "open-in";
const FILE: &str = "file-actions";
const CATALOG: &[(&str, &str, &str)] = &[
    ("finder", "Finder", "com.apple.finder"),
    ("terminal", "Terminal", "com.apple.Terminal"),
    ("ghostty", "Ghostty", "com.mitchellh.ghostty"),
    ("cursor", "Cursor", "com.todesktop.230313mzl4w4u92"),
    ("zed", "Zed", "dev.zed.Zed"),
    ("vscode", "VS Code", "com.microsoft.VSCode"),
    ("iterm", "iTerm", "com.googlecode.iterm2"),
];
struct App {
    id: &'static str,
    name: &'static str,
    bundle: PathBuf,
    icon: Option<Pixels>,
}
enum Action {
    Open(&'static str, PathBuf),
    Reveal(String),
}
impl Action {
    fn run(self, api: &Api, directory: String, headless: bool) -> Result<Option<&'static str>> {
        match self {
            Action::Open(id, bundle) => {
                let path = PathBuf::from(directory);
                if !path.is_absolute() || !path.is_dir() {
                    return Err("Choose a project directory.".into());
                }
                if !bundle.is_dir() {
                    return Err("This application is not installed.".into());
                }
                if headless {
                    return Err("Opening applications requires an interactive window.".into());
                }
                rune::open_paths_with(bundle, [path]).map_err(|e| e.to_string())?;
                Ok(Some(id))
            }
            Action::Reveal(file) => {
                let target: Value = api.get(
                    "/workspace/file-location",
                    &[("directory", &directory), ("path", &file)],
                )?;
                let path = PathBuf::from(string(&target, "path")?);
                if !path.is_absolute() || !path.is_file() {
                    return Err("Choose a regular file.".into());
                }
                if headless {
                    return Err("Showing files in Finder requires an interactive window.".into());
                }
                rune::reveal_path(path).map_err(|e| e.to_string())?;
                Ok(None)
            }
        }
    }
}
fn installed() -> Result<Vec<App>> {
    objc2::rc::autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let mut apps = Vec::new();
        for &(id, name, identifier) in CATALOG {
            let Some(url) =
                workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str(identifier))
            else {
                continue;
            };
            let Some(path) = url.path().filter(|_| url.isFileURL()) else {
                continue;
            };
            let bundle = PathBuf::from(path.to_string());
            if !bundle.is_absolute()
                || !bundle.is_dir()
                || bundle.extension().is_none_or(|e| e != "app")
            {
                continue;
            }
            let icon = rune::image::app_icon_rgba(&bundle, 32)
                .ok()
                .map(|(w, h, data)| Pixels::from_rgba(w, h, data));
            apps.push(App {
                id,
                name,
                bundle,
                icon,
            })
        }
        if apps.is_empty() {
            Err("Could not find installed applications.".into())
        } else {
            Ok(apps)
        }
    })
}
#[derive(Default)]
pub struct Launcher {
    apps: Vec<App>,
    loaded: Option<Instant>,
    loading: bool,
    failed: Option<String>,
    menu: Option<Menu>,
    revision: u64,
}
struct Menu {
    directory: String,
    file: Option<String>,
    index: usize,
    keyboard: bool,
    busy: bool,
    error: Option<String>,
}
impl Launcher {
    pub fn dismiss(&mut self) {
        self.menu = None;
        self.revision += 1
    }
    pub fn open(&self) -> bool {
        self.menu.is_some()
    }
    fn selected(&self, s: &State) -> Option<&App> {
        self.apps
            .iter()
            .find(|app| Some(app.id) == s.prefs.open_in_app.as_deref())
            .or(self.apps.first())
    }
}
impl State {
    pub fn discover_apps(&mut self) {
        if self.launcher.loading
            || self
                .launcher
                .loaded
                .is_some_and(|at| at.elapsed().as_secs() < 300)
        {
            return;
        }
        self.launcher.loading = true;
        self.launcher.failed = None;
        self.work(installed, |s, res| {
            s.launcher.loading = false;
            match res {
                Ok(apps) => {
                    s.launcher.apps = apps;
                    s.launcher.loaded = Some(Instant::now())
                }
                Err(e) => s.launcher.failed = Some(e),
            }
        })
    }
    fn open_actions(&mut self, file: bool, keyboard: bool, tx: &mut Tx) {
        let Some(directory) = self.directory() else {
            return;
        };
        let (directory, path) = if file {
            let Some(Page::Document(path, _)) = &self.panel.page else {
                return;
            };
            let (base, relative) = super::files::target(directory, path);
            (base.to_owned(), Some(relative.to_owned()))
        } else {
            let directory = directory.to_owned();
            self.discover_apps();
            (directory, None)
        };
        if let Some(b) = &self.browser {
            b.freeze(self.wake.clone())
        }
        self.launcher.dismiss();
        self.launcher.menu = Some(Menu {
            directory,
            file: path,
            index: 0,
            keyboard,
            busy: false,
            error: None,
        });
        tx.focus_when_shown("path-item-0", false)
    }
    fn choose_action(&mut self, index: usize, tx: &mut Tx) {
        let Some(menu) = self.launcher.menu.as_mut() else {
            return;
        };
        if menu.busy {
            return;
        }
        let directory = menu.directory.clone();
        let file = menu.file.clone();
        if index == 0 {
            tx.copy(if let Some(path) = &file {
                format!("{}/{path}", directory.trim_end_matches('/'))
            } else {
                directory
            });
            tx.focus(if file.is_some() { FILE } else { PROJECT }, false);
            self.launcher.dismiss();
            return;
        }
        let action = if let Some(file) = file {
            Action::Reveal(file)
        } else {
            let Some(app) = self.launcher.apps.get(index - 1) else {
                self.discover_apps();
                return;
            };
            Action::Open(app.id, app.bundle.clone())
        };
        menu.busy = true;
        menu.error = None;
        let revision = self.launcher.revision;
        let headless = self.headless;
        self.request(
            move |api| action.run(api, directory, headless),
            move |s, result| {
                if s.launcher.revision != revision {
                    return;
                }
                match result {
                    Ok(app) => {
                        if let Some(id) = app {
                            s.prefs.open_in_app = Some(id.to_owned())
                        }
                        s.launcher.dismiss()
                    }
                    Err(e) => {
                        if let Some(m) = &mut s.launcher.menu {
                            m.busy = false;
                            m.error = Some(e)
                        }
                    }
                }
            },
        )
    }
    pub fn launcher_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        let Some(m) = self.launcher.menu.as_mut() else {
            if matches!(e.key, Key::Up | Key::Down) && matches!(tx.focused(), Some(FILE | PROJECT))
            {
                self.open_actions(tx.focused() == Some(FILE), true, tx);
                return true;
            }
            return false;
        };
        let count = if m.file.is_some() {
            2
        } else {
            1 + self.launcher.apps.len() + usize::from(self.launcher.failed.is_some())
        };
        match e.key {
            Key::Escape | Key::Tab => {
                tx.focus(if m.file.is_some() { FILE } else { PROJECT }, false);
                self.launcher.dismiss()
            }
            _ if e.key == Key::Enter || matches!(&e.key,Key::Text(v) if v==" ") => {
                let i = m.index;
                if !tx.key_repeat() {
                    self.choose_action(i, tx)
                }
            }
            Key::Up | Key::Down | Key::Home | Key::End => {
                m.keyboard = true;
                m.index = match e.key {
                    Key::Home => 0,
                    Key::End => count - 1,
                    Key::Up => (m.index + count - 1) % count,
                    _ => (m.index + 1) % count,
                };
                let key = format!("path-item-{}", m.index);
                tx.scroll_into_view(key.clone());
                tx.focus(key, false)
            }
            _ => {}
        }
        true
    }
}
fn app_icon(app: Option<&App>, t: Theme) -> El {
    match app.and_then(|a| a.icon.as_ref()) {
        Some(p) => el().size(16., 16.).pixels_fit(p, rune::SurfaceFit::Fit),
        None => symbol(&glyph::FolderOpen, 16., t.secondary),
    }
}
pub(super) fn trigger(s: &State, t: Theme, file: bool) -> El {
    let mut button = if file {
        t.icon(FILE, "File actions", &glyph::FolderOpen)
            .size(36., 32.)
            .gap(2.)
            .child(symbol(&glyph::ArrowDown01, 10., t.secondary))
    } else {
        t.button(PROJECT, "Open in…")
            .help("Open in…")
            .px(0.)
            .size(36., 36.)
            .center()
            .child(app_icon(s.launcher.selected(s), t))
    };
    if s.launcher
        .menu
        .as_ref()
        .is_some_and(|m| m.file.is_some() == file)
    {
        button = button.fill(t.selected)
    }
    button.on_press(move |s: &mut State, tx: &mut Tx| s.open_actions(file, false, tx))
}
pub fn overlay(s: &State, t: Theme, root: El, h: f32) -> El {
    let l = &s.launcher;
    let Some(m) = &l.menu else { return root };
    let item = |i: usize, name: &str, icon: El, selected: bool| {
        let mut b = t
            .button(&format!("path-item-{i}"), name)
            .role("menuitem")
            .gap(10.)
            .w_full()
            .h(32.)
            .child(icon)
            .child(label(name, 13., 400., t.ink).grow(1.))
            .disabled(m.busy)
            .on_press(move |s: &mut State, tx: &mut Tx| s.choose_action(i, tx));
        if m.keyboard && m.index == i {
            b = b.fill(t.selected)
        }
        if selected {
            b = b.child(symbol(&glyph::Tick02, 16., t.ink))
        }
        b
    };
    let mut card = col()
        .key("path-menu")
        .role("menu")
        .label(m.file.as_ref().map_or_else(
            || "Open project in application".into(),
            |v| format!("Actions for {v}"),
        ))
        .w(224.)
        .max_h((h - 64.).clamp(66., 480.))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(6.)
        .fill(t.elevated)
        .border(1., t.border)
        .radius(12.)
        .shadow(5., 18., t.shadow)
        .child(item(
            0,
            "Copy Path",
            symbol(&glyph::Copy01, 16., t.ink),
            false,
        ));
    if m.file.is_some() {
        card = card.child(item(
            1,
            "Show in Finder",
            symbol(&glyph::FolderOpen, 16., t.ink),
            false,
        ));
    } else {
        card = card.child(
            col()
                .w_full()
                .py(5.)
                .child(el().w_full().h(1.).fill(t.border)),
        );
        let selected = l.selected(s).map(|a| a.id);
        for (i, app) in l.apps.iter().enumerate() {
            card = card.child(item(
                i + 1,
                app.name,
                app_icon(Some(app), t),
                selected == Some(app.id),
            ))
        }
        if l.loading && l.apps.is_empty() {
            card = card.child(label("Finding installed apps…", 12., 400., t.secondary).padding(8.))
        }
        if let Some(error) = &l.failed {
            card = card
                .child(label(error, 12., 400., t.error).w_full().wrap_anywhere())
                .child(item(
                    l.apps.len() + 1,
                    "Retry",
                    symbol(&glyph::Refresh, 16., t.secondary),
                    false,
                ))
        }
    }
    if let Some(error) = &m.error {
        card = card.child(
            text(error.clone())
                .font(TextStyle::new(12., 400.).lh(18.))
                .color(t.error)
                .role("alert")
                .padding(8.)
                .w_full()
                .wrap_anywhere(),
        )
    }
    root.child(
        el().absolute(0., 0.)
            .w_full()
            .h_full()
            .on_press(|s: &mut State| s.launcher.dismiss()),
    )
    .child(card.anchored_fit(
        if m.file.is_some() { FILE } else { PROJECT },
        Side::Bottom,
        Align::End,
        6.,
    ))
}
