use super::*;

#[derive(serde::Deserialize)]
pub(super) struct Permission {
    id: String,
    #[serde(rename = "sessionID")]
    session: String,
    action: String,
    message: Option<String>,
    resources: Vec<String>,
    #[serde(default)]
    save: Vec<String>,
    #[serde(skip)]
    owner: Option<Arc<()>>,
    #[serde(skip)]
    error: Option<String>,
}

pub(super) fn read(api: &Api, session: &str) -> Result<Vec<Permission>> {
    let items: Vec<Permission> = api.get(&format!("/sessions/{session}/permissions"), &[])?;
    let mut seen = HashSet::new();
    for p in &items {
        if p.session != session
            || !seen.insert(&p.id)
            || p.id.is_empty()
            || !p
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("Unexpected permission request.".into());
        }
    }
    Ok(items)
}

impl Chat {
    pub(super) fn set_permissions(&mut self, mut items: Vec<Permission>) {
        // An event snapshot can arrive while a decision is in flight. Keep
        // ownership and inline errors only for requests still on the server.
        if !self.pending.is_empty() {
            let mut previous: HashMap<_, _> = self
                .pending
                .drain(..)
                .map(|p| (p.id, (p.owner, p.error)))
                .collect();
            for p in &mut items {
                if let Some((owner, error)) = previous.remove(&p.id) {
                    p.owner = owner;
                    p.error = error;
                }
            }
        }
        self.permission_error = None;
        self.pending = items;
        self.permission_version += 1
    }
    pub(crate) fn can_grant(&self, id: &str) -> bool {
        self.pending.iter().any(|p| p.id == id && p.owner.is_none())
    }
}

impl State {
    fn decide(&mut self, scope: Scope, session: &str, id: &str, decision: &str) {
        if scope.id(self) != session || self.drafts.access_busy(session) {
            return;
        }
        let c = scope.get_mut(self);
        let Some(p) = c.pending.iter_mut().find(|p| p.id == id) else {
            return;
        };
        if p.owner.is_some() || decision == "always" && p.save.is_empty() {
            return;
        }
        let owner = Arc::new(());
        p.owner = Some(owner.clone());
        p.error = None;
        c.permission_version += 1;
        let path = format!("/sessions/{session}/permissions/{id}");
        let body = serde_json::json!({"decision":decision});
        self.request(
            move |api| api.post(&path, body),
            move |s, res| {
                let c = scope.get_mut(s);
                let Some(i) = c
                    .pending
                    .iter()
                    .position(|p| p.owner.as_ref().is_some_and(|o| Arc::ptr_eq(o, &owner)))
                else {
                    return;
                };
                c.permission_version += 1;
                match res {
                    Ok(_) => {
                        let session = c.pending.remove(i).session;
                        s.sidebar_due();
                        if scope == Scope::Child {
                            s.child_requests_changed(&session)
                        } else {
                            s.load_permissions()
                        }
                    }
                    Err(e) => {
                        let p = &mut c.pending[i];
                        p.owner = None;
                        p.error = Some(e)
                    }
                }
            },
        )
    }
}

pub(super) fn cards(s: &State, scope: Scope, t: Theme, width: f32) -> El {
    let c = scope.get(s);
    let busy = s.drafts.access_busy(scope.id(s));
    col()
        .key("approvals")
        .w_full()
        .growth(Default::default())
        .virtual_rows(
            c.pending.len(),
            195.,
            move |s: &State, i| format!("permission-{}", scope.get(s).pending[i].id).into(),
            move |s: &State, i| card(&scope.get(s).pending[i], scope, t, width, busy),
        )
        .virtual_rows_version((c.permission_version, width.to_bits(), busy))
}

fn card(p: &Permission, scope: Scope, t: Theme, width: f32, busy: bool) -> El {
    let mut card = col()
        .role("region")
        .label("Permission request")
        .w_full()
        .radius(12.)
        .border(1., t.border)
        .padding(17.)
        .child(
            text(p.action.clone())
                .w_full()
                .wrap_anywhere()
                .font(TextStyle::new(14., 600.).lh(21.))
                .color(t.ink)
                .pb(8.),
        );
    let message = p.message.as_ref().filter(|m| !m.is_empty());
    if let Some(message) = message {
        card = card.child(
            text(message.clone())
                .w_full()
                .wrap_anywhere()
                .selectable(true)
                .font(TextStyle::new(13., 400.).lh(19.5))
                .color(t.ink),
        )
    }
    // Adjacent heading and resource margins collapse when there is no message.
    card = card
        .child(el().h(if message.is_some() { 10. } else { 2. }))
        .child(
            col()
                .key(format!("resources-{}", p.id))
                .w_full()
                .max_h(320.)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    text(p.resources.join("\n"))
                        .w_full()
                        .wrap_anywhere()
                        .selectable(true)
                        .font(TextStyle::new(12., 400.).mono().lh(19.2))
                        .color(t.ink),
                ),
        );
    let mut actions = col().w_full().pt(16.).gap(8.);
    let mut line = row().w_full().gap(8.);
    let mut used = 0.;
    let room = width - 34.;
    for (action, name, w) in [
        ("once", "Allow once", 84.),
        ("always", "Always allow", 94.),
        ("reject", "Reject", 56.),
        ("access", "Enable full access…", 134.),
    ] {
        if action == "always" && p.save.is_empty() {
            continue;
        }
        if used > 0. && used + w > room {
            actions = actions.child(line);
            line = row().w_full().gap(8.);
            used = 0.;
        }
        used += w + 8.;
        let id = p.id.clone();
        let session = p.session.clone();
        let once = action == "once";
        let mut button = t
            .button(
                &format!("{action}-{id}"),
                if action == "access" {
                    "Enable full access for this thread"
                } else {
                    name
                },
            )
            .size(w.min(room), 28.)
            .px(0.)
            .center()
            .radius(8.)
            .disabled(busy || p.owner.is_some());
        if once {
            button = t.primary(button)
        } else if action == "always" {
            button = t.ceramic(button)
        }
        let color = match action {
            "once" => t.surface,
            "always" => t.ink,
            _ => t.secondary,
        };
        line = line.child(
            button
                .child(label(name, 12., if once { 600. } else { 500. }, color))
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    if action == "access" {
                        if scope.id(s) == session && scope.get(s).can_grant(&id) {
                            s.request_access(session.clone(), id.clone(), tx)
                        }
                    } else {
                        s.decide(scope, &session, &id, action)
                    }
                }),
        );
    }
    card = card.child(actions.child(line));
    if let Some(error) = &p.error {
        card = card.child(
            text(error.clone())
                .role("alert")
                .w_full()
                .wrap_anywhere()
                .color(t.error)
                .font(TextStyle::new(13., 400.).lh(19.5)),
        )
    }
    col().w_full().pb(20.).child(card)
}
