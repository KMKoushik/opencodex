use super::*;
use rune::{Align, Color, Side, text};
use rune_kit::{Markdown, MarkdownStyle};

const EMPTY: [&str; 4] = [
    "Nothing planned for today.",
    "Nothing else this week.",
    "Ideas and later work go here.",
    "Completed tasks stay here for two weeks.",
];
const ASSIGNEES: [&str; 3] = ["Everyone", "Me", "Agent"];
const ANCHORS: [&str; 4] = ["filter", "project", "bucket", "assign"];

pub(super) fn project_name<'a>(s: &'a State, dir: Option<&'a str>) -> &'a str {
    match dir {
        None => "All projects",
        Some("") => "No project",
        Some(dir) => s
            .sidebar
            .projects
            .iter()
            .find(|p| p.canonical == dir)
            .map_or_else(|| dir.rsplit('/').next().unwrap_or(dir), |p| p.title()),
    }
}
pub(super) fn select(t: Theme, menu: Menu, name: &str) -> El {
    t.button(ANCHORS[menu as usize], name)
        .w_full()
        .h(28.)
        .border(1., t.border)
        .fill(t.hover)
        .child(label(name, 12., 400., t.ink).grow(1.))
        .child(symbol(&glyph::ArrowDown01, 13., t.muted))
        .on_press(move |s: &mut State| s.board.menu = Some(menu))
}
fn options(s: &State, t: Theme, menu: Menu) -> El {
    let mut list = col()
        .key("task-options")
        .w(204.)
        .max_h(290.)
        .padding(5.)
        .radius(10.)
        .fill(t.elevated)
        .border(1., t.border)
        .shadow(6., 18., t.shadow)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    let n = match menu {
        Menu::Assignee => 2,
        Menu::Bucket => 4,
        _ => s.sidebar.projects.len() + 1 + usize::from(menu == Menu::Filter),
    };
    for i in 0..n {
        let project = i.checked_sub(1 + usize::from(menu == Menu::Filter));
        if matches!(menu, Menu::Filter | Menu::Project)
            && project.is_some_and(|j| s.sidebar.projects[j].id.is_empty())
        {
            continue;
        }
        let name = match menu {
            Menu::Assignee => ASSIGNEES[i + 1],
            Menu::Bucket => NAMES[i],
            Menu::Filter if i == 0 => "All projects",
            _ => project.map_or("No project", |j| s.sidebar.projects[j].title()),
        };
        let mut item = t.button(&format!("option-{i}"), name).w_full();
        if matches!(menu, Menu::Filter | Menu::Project)
            && let Some(j) = project
        {
            item = item.child(s.sidebar.icon(j, t, 14.))
        }
        let dir = project
            .and_then(|j| s.sidebar.projects.get(j))
            .map(|p| p.canonical.clone());
        list = list.child(item.child(label(name, 13., 400., t.ink)).on_press(
            move |s: &mut State| {
                s.board.menu = None;
                if menu == Menu::Filter {
                    if !s.finish_task_edit() {
                        return;
                    }
                    s.board.filter = (i != 0).then(|| dir.clone().unwrap_or_default());
                    s.board.edit = None;
                    s.board.index(s.prefs.task_assignee)
                } else if let Some(e) = &mut s.board.edit {
                    match menu {
                        Menu::Bucket => e.bucket = i,
                        Menu::Assignee => e.agent = i == 1,
                        _ => {
                            e.project = s
                                .sidebar
                                .projects
                                .iter()
                                .find(|p| Some(&p.canonical) == dir.as_ref())
                                .map_or(Value::Null, |p| json!({"id":p.id,"directory":p.canonical}))
                        }
                    }
                }
            },
        ))
    }
    list.anchored_fit(ANCHORS[menu as usize], Side::Bottom, Align::End, 4.)
}
fn date(v: &Value) -> Option<chrono::NaiveDate> {
    Some(
        chrono::DateTime::from_timestamp_millis(v.as_i64()?)?
            .with_timezone(&Local)
            .date_naive(),
    )
}
pub(super) fn delayed(item: &Value, today: Option<chrono::NaiveDate>) -> i64 {
    today
        .zip(date(&item["time"]["moved"]))
        .map_or(0, |(now, start)| (now - start).num_days().max(0))
}
fn tint(i: usize, t: Theme) -> Color {
    match i {
        0 => Color::srgb(if t.dark { 0xe2b85a } else { 0x936515 }),
        1 => Color::srgb(0x356fcd),
        2 => Color::srgb(if t.dark { 0x9d8bd4 } else { 0x674ac2 }),
        _ => t.success,
    }
}
fn drop_target(element: El, i: usize, at: Option<usize>) -> El {
    let index =
        move |p: rune::PointerEvent| at.map_or(usize::MAX, |j| j + usize::from(p.y > p.h * 0.5));
    element
        .on_payload_hover(move |s: &mut State, h, _| {
            s.board.drag = h.point().filter(|_| !h.left()).map(|p| (i, index(p)));
        })
        .on_payload_drop_as(move |s: &mut State, Drag(id): &Drag, p, _| {
            s.board.drag = None;
            let b = &s.board;
            let Some(n) = b.items.iter().position(|v| v["id"] == *id) else {
                return;
            };
            let mut change = json!({});
            if b.items[n]["bucket"] != BUCKETS[i] {
                change["bucket"] = BUCKETS[i].into()
            }
            if i != 3 {
                let column = &b.columns[i];
                let slot = index(p).min(column.len());
                let before = column[..slot].iter().rev().find(|k| **k != n);
                let after = column[slot..].iter().find(|k| **k != n);
                if column.get(slot) == Some(&n) || slot > 0 && column[slot - 1] == n {
                    return;
                }
                let order = |k: &usize| b.items[*k]["order"].as_f64().unwrap_or_default();
                change["order"] = match (before.map(order), after.map(order)) {
                    (Some(a), Some(b)) => a.midpoint(b),
                    (Some(a), None) => a + 1.,
                    (None, Some(b)) => b - 1.,
                    _ => 1.,
                }
                .into()
            }
            if change["bucket"].is_string() || change["order"].is_number() {
                s.task(Write::Change(id.clone(), change))
            }
        })
}
fn meta(s: &State, t: Theme, n: usize, i: usize) -> El {
    let item = &s.board.items[n];
    let agent = item["assignee"] == "agent";
    let purple = tint(2, t);
    let badge = || row().size(22., 20.).radius(5.).center().fill(t.hover);
    let mut meta = row().w_full().gap(4.).center_y().child(if agent {
        badge()
            .help("For an agent")
            .fill(purple.alpha(0.08))
            .child(symbol(&glyph::Bot, 13., purple))
    } else {
        badge()
            .help("For you")
            .child(symbol(&glyph::User, 13., t.secondary))
    });
    if let Some(dir) = item["project"]["directory"].as_str() {
        let icon = s
            .sidebar
            .projects
            .iter()
            .position(|p| p.canonical == dir)
            .map_or_else(
                || symbol(&glyph::Folder01, 13., t.secondary),
                |j| s.sidebar.icon(j, t, 14.),
            );
        meta = meta.child(
            badge()
                .help(project_name(s, Some(dir)).to_owned())
                .child(icon),
        )
    }
    for (key, name) in [
        ("workSessionID", "Open the agent’s chat"),
        ("sessionID", "Open the chat that added this task"),
    ] {
        if let Some(id) = item[key].as_str() {
            let url = format!("opencodex://session/{id}");
            meta = meta.child(
                t.icon(&format!("{key}-{n}"), name, &glyph::Message01)
                    .size(22., 20.)
                    .fill(t.hover)
                    .on_press(move |s: &mut State| {
                        s.session_link(&url);
                    }),
            )
        }
    }
    let mut out = col().w_full().gap(4.);
    if agent && i != 3 && item["workSessionID"].is_null() {
        if item["project"].is_null() {
            out = out.child(meta);
            meta = row()
                .gap(4.)
                .center_y()
                .h(20.)
                .child(symbol(&glyph::Play, 11., t.muted))
                .child(label("Needs a project", 11., 500., t.muted))
        } else {
            let id = item["id"].as_str().unwrap_or_default().to_owned();
            let directory = item["project"]["directory"].as_str().map(str::to_owned);
            let starting = s.board.starting.as_ref() == Some(&id);
            meta = meta.child(
                t.button(&format!("start-{n}"), "Start agent")
                    .disabled(s.board.starting.is_some())
                    .px(6.)
                    .gap(4.)
                    .h(20.)
                    .fill(purple.alpha(0.08))
                    .child(symbol(&glyph::Play, 11., purple))
                    .child(label(
                        if starting { "Starting…" } else { "Start" },
                        11.5,
                        550.,
                        purple,
                    ))
                    .on_press(move |s: &mut State| {
                        s.task(Write::Start(id.clone(), s.task_input(directory.as_deref())))
                    }),
            )
        }
    }
    out = out.child(meta);
    if i == 0
        && let days = delayed(item, s.board.date)
        && days > 0
    {
        let message = if days == 1 {
            "From yesterday".into()
        } else {
            format!("Delayed {days} days")
        };
        out = out.child(
            row()
                .h(20.)
                .px(7.)
                .gap(5.)
                .radius(5.)
                .center_y()
                .fill(t.warning.alpha(0.065))
                .child(symbol(&glyph::Clock01, 12., t.warning))
                .child(label(&message, 11.5, 500., t.warning)),
        )
    }
    if i == 3
        && let (Some(today), Some(day)) = (s.board.date, date(&item["time"]["completed"]))
    {
        let date = match (today - day).num_days() {
            0 => "Today".into(),
            1 => "Yesterday".into(),
            _ => day.format("%b %e").to_string(),
        };
        out = out.child(label(&date, 11.5, 400., t.secondary))
    }
    out
}
fn card(s: &State, t: Theme, i: usize, j: usize) -> El {
    let n = s.board.columns[i][j];
    let item = &s.board.items[n];
    let id = item["id"].as_str().unwrap_or_default().to_owned();
    let wrap = col().w_full().pb(6.);
    if s.board
        .edit
        .as_ref()
        .is_some_and(|e| e.id.as_ref() == Some(&id))
    {
        return wrap.child(editor(s, t));
    }
    let title = item["title"].as_str().unwrap_or_default();
    let done = i == 3;
    let bucket = if done {
        item["reopen"].as_str().unwrap_or("today")
    } else {
        "done"
    }
    .to_owned();
    let mut check = el()
        .key(format!("done-{id}"))
        .role("checkbox")
        .focusable(true)
        .label(format!(
            "{} {title}",
            if done { "Reopen" } else { "Complete" }
        ))
        .size(17., 17.)
        .radius(9.)
        .border(1.5, t.muted)
        .center();
    if done {
        check = check
            .fill(t.success)
            .child(symbol(&glyph::Tick02, 11., t.surface))
    }
    let mut name = text(title.to_owned())
        .w_full()
        .wrap_anywhere()
        .font(TextStyle::new(13., 400.).lh(19.))
        .color(if done { t.muted } else { t.ink });
    if done {
        name = name.strike(0, title.len(), None)
    }
    let mut body = col().w(0.).grow(1.).gap(6.).child(
        name.key(format!("task-{n}"))
            .drag_payload(Drag(id.clone()))
            .role("button")
            .focusable(true)
            .on_press(move |s: &mut State, tx: &mut rune::Tx| s.edit_task(Some(n), i, tx)),
    );
    if let Some(notes) = item["notes"].as_str().filter(|v| !v.trim().is_empty()) {
        body = body.child(
            col()
                .w_full()
                .max_h(73.)
                .clip_rounded(0.)
                .drag_payload(Drag(id.clone()))
                .on_press(move |s: &mut State, tx: &mut rune::Tx| s.edit_task(Some(n), i, tx))
                .child(
                    Markdown::new(notes.to_owned())
                        .key(format!("notes-{id}"))
                        .tasks_read_only()
                        .render(
                            &MarkdownStyle::neutral(t.dark)
                                .text(t.secondary)
                                .body_font(TextStyle::new(12.5, 400.).lh(18.))
                                .list(13., 2.),
                        ),
                ),
        )
    }
    let content = row()
        .w_full()
        .pl(11.)
        .pr(8.)
        .py(10.)
        .gap(10.)
        .fill(t.elevated)
        .radius(10.)
        .border(1., t.border)
        .drag_payload(Drag(id.clone()))
        .on_payload_drag_end(|s: &mut State, _, _| s.board.drag = None)
        .child(check.on_press(move |s: &mut State| {
            s.task(Write::Change(id.clone(), json!({"bucket":bucket})))
        }))
        .hover_group()
        .child(body.child(meta(s, t, n, i)))
        .child(
            t.icon(&format!("remove-{n}"), "Delete", &glyph::Delete02)
                .size(24., 24.)
                .group_opacity(0., 1.)
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    s.edit_task(Some(n), i, tx);
                    if let Some(edit) = &mut s.board.edit {
                        edit.deleting = true
                    }
                }),
        );
    let mut out = drop_target(wrap.child(content), i, Some(j));
    if let Some((bucket, k)) = s.board.drag
        && bucket == i
        && (k == j || j + 1 == s.board.columns[i].len() && k > j)
    {
        let line = el().h(2.).w_full().radius(1.).fill(tint(i, t));
        out = if k == j {
            out.child(line.absolute(0., 0.))
        } else {
            out.child(line)
        }
    }
    out
}
fn column(s: &State, t: Theme, i: usize, w: f32) -> El {
    let b = &s.board;
    let len = b.columns[i].len();
    let adding = b
        .edit
        .as_ref()
        .is_some_and(|e| e.id.is_none() && e.bucket == i);
    let icon = [
        &glyph::Sun03,
        &glyph::Calendar03,
        &glyph::Archive03,
        &glyph::CheckmarkCircle02,
    ][i];
    let mut bar = row()
        .w_full()
        .h(30.)
        .pl(6.)
        .gap(8.)
        .center_y()
        .child(symbol(icon, 16., tint(i, t)))
        .child(label(NAMES[i], 13., 600., t.ink))
        .child(
            row()
                .min_w(20.)
                .h(19.)
                .radius(10.)
                .px(5.)
                .center()
                .fill(t.hover)
                .child(label(&len.to_string(), 11., 500., t.muted)),
        )
        .child(spacer());
    let add = move |s: &mut State, tx: &mut rune::Tx| s.edit_task(None, i, tx);
    if i != 3 {
        bar = bar.child(
            t.icon(&format!("add-{i}"), "Add task", &glyph::Add01)
                .on_press(add),
        )
    }
    let mut list = col().w_full().key(BUCKETS[i]).shrink().scroll(ScrollSpec {
        stick_bottom: false,
    });
    if len > 0 {
        list = list.child(
            col()
                .w_full()
                .growth(Default::default())
                .virtual_rows(
                    len,
                    76.,
                    move |s: &State, j| {
                        s.board.items[s.board.columns[i][j]]["id"]
                            .as_str()
                            .unwrap_or_default()
                            .into()
                    },
                    move |s: &State, j| card(s, t, i, j),
                )
                .virtual_rows_version(b.version),
        )
    } else if !adding {
        list = list.child(
            col().w_full().px(8.).pt(14.).pb(12.).items_center().child(
                text(EMPTY[i])
                    .font(TextStyle::new(12.5, 400.).lh(18.))
                    .color(t.muted)
                    .wrap(),
            ),
        )
    }
    if adding {
        list = list.child(editor(s, t))
    } else if i != 3 {
        list = list.child(
            t.button(&format!("new-task-{i}"), "New task")
                .w_full()
                .h(32.)
                .child(symbol(&glyph::Add01, 14., t.muted))
                .child(label("New task", 13., 400., t.muted))
                .on_press(add),
        )
    }
    let active = b.drag.is_some_and(|(j, _)| i == j);
    let column = col()
        .w(w)
        .min_h(160.)
        .max_h_full()
        .shrink()
        .padding(8.)
        .gap(6.)
        .radius(14.)
        .fill(t.under)
        .border(1., if active { tint(i, t) } else { t.border })
        .child(bar)
        .child(list);
    drop_target(column, i, None)
}
pub(super) fn view(s: &State, t: Theme, space: f32, mut out: El) -> El {
    let b = &s.board;
    let open = b.columns[..3].iter().map(Vec::len).sum::<usize>();
    let delayed = b.delayed;
    let summary = if delayed == 0 {
        format!("{open} open")
    } else {
        format!("{open} open · {delayed} delayed")
    };
    let mut segment = row()
        .padding(2.)
        .h(32.)
        .center_y()
        .radius(10.)
        .fill(t.under);
    for (i, name) in ASSIGNEES.iter().enumerate() {
        let item = t
            .button(&format!("assignee-{i}"), name)
            .h(28.)
            .child(label(name, 12., 500., t.secondary))
            .on_press(move |s: &mut State| {
                if !s.finish_task_edit() {
                    return;
                }
                s.prefs.task_assignee = i as u8;
                s.board.edit = None;
                s.board.index(i as u8)
            });
        segment = segment.child(if s.prefs.task_assignee as usize == i {
            item.fill(t.selected)
        } else {
            item
        })
    }
    let header = row()
        .w_full()
        .h(48.)
        .items_end()
        .gap(8.)
        .child(
            col()
                .gap(3.)
                .child(label("Tasks", 20., 600., t.ink))
                .child(label(&summary, 13., 400., t.muted)),
        )
        .child(spacer())
        .child(segment)
        .child(
            select(t, Menu::Filter, project_name(s, b.filter.as_deref()))
                .w(200.)
                .h(32.),
        );
    let width = (space - 48.).clamp(964., 1392.);
    let mut columns = row().w(width).h_full().gap(12.).items_start();
    for i in 0..4 {
        columns = columns.child(column(s, t, i, (width - 36.) / 4.))
    }
    if b.edit.is_some() {
        out = out.on_background_press(|s: &mut State| {
            s.finish_task_edit();
        });
    }
    out = out.gap(18.).child(header);
    let banner = || {
        row()
            .w_full()
            .center_y()
            .pl(14.)
            .pr(8.)
            .py(8.)
            .gap(12.)
            .radius(10.)
            .border(1., t.border)
    };
    if b.plugin["state"] == "outdated" {
        out = out.child(
            banner()
                .child(
                    label(
                        "A newer version of the Tasks plugin is available.",
                        13.,
                        400.,
                        t.secondary,
                    )
                    .w(0.)
                    .grow(1.)
                    .wrap(),
                )
                .child(
                    button(t, "install", "Update")
                        .disabled(b.busy)
                        .on_press(|s: &mut State| s.task(Write::Install)),
                ),
        )
    }
    if let Some(message) = &b.action_error {
        out = out.child(
            banner().role("alert").child(
                label(message, 13., 400., t.secondary)
                    .w_full()
                    .wrap_anywhere(),
            ),
        )
    }
    out = out.child(
        row()
            .w_full()
            .h(0.)
            .grow(1.)
            .key("task-columns")
            .scroll_x()
            .child(columns),
    );
    if let Some(menu) = b.menu {
        out = out
            .child(
                el().absolute(0., 0.)
                    .w_full()
                    .h_full()
                    .on_press(|s: &mut State| s.board.menu = None),
            )
            .child(options(s, t, menu))
    }
    out
}
