use super::*;
use crate::studio::view::list_row;

fn pr_url(who: &Identity, n: u64) -> String {
    format!("https://github.com/{}/pull/{n}", who.repo)
}
fn open_url(ui: &mut Ui<'_>, l: Lang, url: String) {
    if open::that_detached(url).is_err() {
        ui.toast(l.t("pr_open_failed"));
    }
}
fn links(ui: &mut Ui<'_>, l: Lang, who: &Identity, n: u64) {
    if icon(ui, I::Copy, l.t("pr_copy")) {
        ui.copy_text(pr_url(who, n));
        ui.toast(l.t("copied"));
    }
    if icon(ui, I::ExternalLink, l.t("pr_site")) {
        open_url(ui, l, pr_url(who, n));
    }
}
fn branch_line(ui: &mut Ui<'_>, item: &Item) {
    let info = format!("{}   ·   {}  ←  {}", item.author, item.base, item.branch);
    ui.text(&info)
        .w_fill()
        .text_size(12)
        .muted()
        .truncate()
        .tooltip(&info);
}
fn identity(ui: &mut Ui<'_>, who: &Identity) {
    ui.row().items_center().w_fill().gap(8).children(|ui| {
        ui.icon(I::Link).size(15);
        ui.text(&who.repo)
            .font_medium()
            .w_fill()
            .truncate()
            .tooltip(&who.repo);
        ui.text(format!("@{}", who.login))
            .muted()
            .text_size(12)
            .truncate();
    });
}

fn tabs<T: Copy + PartialEq>(ui: &mut Ui<'_>, values: &[(T, String)], current: T) -> Option<T> {
    let mut next = None;
    ui.row().w_fill().gap(4).children(|ui| {
        for (value, label) in values {
            let b = ui.button(label).small().w_fill();
            if (if current == *value {
                b.primary()
            } else {
                b.ghost()
            })
            .clicked()
            {
                next = Some(*value)
            }
        }
    });
    next
}

fn listing(
    ui: &mut Ui<'_>,
    l: Lang,
    list: &Listing,
    search: &mut String,
    create: &mut Option<Creation>,
) -> Option<Task> {
    let t = ui.theme();
    let mut task = None;
    let s = &list.session;
    identity(ui, &s.who);
    ui.row().w_fill().items_center().gap(5).children(|ui| {
        ui.text_input(search)
            .w_fill()
            .clearable()
            .placeholder(l.t("pr_search"))
            .response();
        if icon(ui, I::Refresh, l.t("desk_refresh")) {
            task = Some(Task::List(list.kind, None))
        }
        let button = ui
            .button(l.t("pr_create"))
            .small()
            .outline()
            .icon(I::Plus)
            .disabled(s.local.is_none())
            .tooltip(l.t("pr_create_hint"));
        if button.clicked()
            && let Some(branch) = &s.local
        {
            *create = Some(Creation {
                who: s.who.clone(),
                branch: branch.clone(),
                base: s.default_branch.clone(),
                title: String::new(),
                body: String::new(),
                draft: true,
            });
        }
    });
    let kinds = [ListKind::Open, ListKind::Merged, ListKind::Closed]
        .map(|kind| (kind, l.t(kind.label()).to_owned()));
    if let Some(kind) = tabs(ui, &kinds, list.kind)
        && list.kind != kind
    {
        task = Some(Task::List(kind, None))
    }
    let q = search.trim().to_lowercase();
    let lookup = q.trim_start_matches('#');
    if let Some(n) = lookup
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && *n < i32::MAX as u64)
        && ui
            .button(format!("{} #{n}", l.t("desk_open")))
            .small()
            .outline()
            .clicked()
    {
        task = Some(Task::Open(s.who.clone(), n));
    }
    let mut count = 0;
    for row in &list.rows {
        if !q.is_empty()
            && !row.num.to_string().contains(lookup)
            && ![&row.title, &row.author, &row.branch, &row.base]
                .iter()
                .any(|s| s.to_lowercase().contains(&q))
        {
            continue;
        }
        count += 1;
        ui.key(row.num, |ui| {
            ui.column().w_fill().gap(3).children(|ui| {
                let label = format!("#{}  {}", row.num, row.title);
                if list_row(ui, &label, false, |ui| {
                    ui.text(format!("#{}", row.num))
                        .text_color(t.ring)
                        .text_size(12);
                    ui.text(&row.title)
                        .font_medium()
                        .text_size(13)
                        .w_fill()
                        .truncate();
                    if row.draft && row.state == ListKind::Open {
                        ui.text(l.t("pr_draft")).text_size(12).muted();
                    }
                    ui.icon(I::ChevronRight)
                        .size(15)
                        .text_color(t.muted_foreground);
                }) {
                    task = Some(Task::Open(s.who.clone(), row.num));
                }
                ui.row()
                    .w_fill()
                    .px(10)
                    .items_center()
                    .gap(7)
                    .children(|ui| {
                        branch_line(ui, row);
                        counts(ui, row.added, row.removed);
                    });
            });
        });
        line(ui);
    }
    if count == 0 {
        parts::empty(ui, I::Search, l.t("pr_empty"))
    }
    if let Some(cursor) = &list.next
        && ui.button(l.t("pr_more")).small().outline().clicked()
    {
        task = Some(Task::List(list.kind, Some((s.who.clone(), cursor.clone()))))
    }
    task
}

fn creation(ui: &mut Ui<'_>, l: Lang, c: &mut Creation) -> Option<Task> {
    let t = ui.theme();
    identity(ui, &c.who);
    ui.text(l.t("pr_create_hint"))
        .text_size(12)
        .muted()
        .w_fill();
    parts::card(ui, |ui| {
        ui.text(format!("{}   ·   {}", c.branch.name, &c.branch.sha[..10]))
            .w_fill()
            .font_medium()
            .truncate()
            .tooltip(&c.branch.sha);
        ui.row().w_fill().items_center().gap(7).children(|ui| {
            ui.text(l.t("pr_base")).muted();
            ui.text_input(&mut c.base)
                .w_fill()
                .aria_label(l.t("pr_base"))
                .response();
        });
    });
    ui.text_input(&mut c.title)
        .w_fill()
        .aria_label(l.t("pr_title"))
        .placeholder(l.t("pr_title"))
        .response();
    ui.textarea(&mut c.body)
        .multiline(5)
        .w_fill()
        .placeholder(l.t("pr_description"))
        .response();
    ui.checkbox(&mut c.draft, l.t("pr_draft"));
    let valid = valid_branch(&c.base)
        && c.branch.name != c.base
        && !c.title.trim().is_empty()
        && c.title.len() <= 256
        && safe_body(&c.body);
    if !valid {
        ui.text(l.t("pr_bad_create"))
            .text_size(12)
            .text_color(t.muted_foreground)
            .w_fill();
    }
    ui.button(l.t("pr_preview"))
        .primary()
        .disabled(!valid)
        .clicked()
        .then(|| Task::Preview(c.clone()))
}

fn header(ui: &mut Ui<'_>, l: Lang, p: &Detail) -> bool {
    let t = ui.theme();
    let item = &p.item;
    let mut refresh = false;
    ui.row().w_fill().items_center().gap(5).children(|ui| {
        ui.text(format!("{}  #{}", p.target.who.repo, item.num))
            .font_medium()
            .w_fill()
            .truncate();
        links(ui, l, &p.target.who, item.num);
        refresh = icon(ui, I::Refresh, l.t("desk_refresh"));
    });
    ui.text(&item.title)
        .font_semibold()
        .text_size(16)
        .w_fill()
        .selectable();
    branch_line(ui, item);
    ui.row().w_fill().gap(7).items_center().children(|ui| {
        parts::badge(ui, I::Info, t.ring, l.t(item.label()));
        ui.text(format!("{} · {}", l.t(p.status), &p.target.head.sha[..8]))
            .text_size(12)
            .w_fill()
            .truncate()
            .tooltip(&p.target.head.sha);
        counts(ui, item.added, item.removed);
    });
    refresh
}
fn overview(ui: &mut Ui<'_>, l: Lang, p: &Detail) {
    if !p.body.is_empty() {
        parts::card(ui, |ui| {
            ui.text(state::short(&p.body, 6000))
                .w_fill()
                .text_size(13)
                .selectable();
        });
    }
    ui.text(l.t("pr_activity")).font_medium().text_size(13);
    if p.messages.is_empty() {
        parts::empty(ui, I::MessageSquare, l.t("pr_quiet"))
    }
    for msg in &p.messages {
        ui.column().w_fill().gap(5).children(|ui| {
            ui.row().gap(8).w_fill().items_center().children(|ui| {
                ui.text(&msg.author)
                    .w_fill()
                    .text_size(13)
                    .font_medium()
                    .truncate();
                if let Some(key) = msg.status {
                    ui.text(l.t(key)).text_size(12).muted();
                }
                ui.text(msg.date.split('T').next().unwrap_or_default())
                    .muted()
                    .text_size(12);
            });
            if !msg.body.is_empty() {
                ui.text(&msg.body).w_fill().text_size(13).selectable();
            }
        });
        line(ui);
    }
}
fn checks(ui: &mut Ui<'_>, l: Lang, p: &Detail) {
    let t = ui.theme();
    if p.checks.is_empty() {
        parts::empty(ui, I::Info, l.t("pr_no_checks"));
    }
    for row in &p.checks {
        let (ic, color) = match row.state {
            CheckState::Failed => (I::Error, t.danger),
            CheckState::Passed => (I::Check, parts::good(t)),
            CheckState::Pending => (I::Clock, t.warning),
            _ => (I::Info, t.muted_foreground),
        };
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.icon(ic).size(15).text_color(color);
            ui.text(&row.name)
                .text_size(13)
                .w_fill()
                .truncate()
                .tooltip(&row.name);
            ui.text(l.t(row.state.label()))
                .text_color(color)
                .text_size(12);
            if let Some(id) = row.run
                && icon(ui, I::ExternalLink, l.t("pr_run"))
            {
                open_url(
                    ui,
                    l,
                    format!("https://github.com/{}/actions/runs/{id}", p.target.who.repo),
                );
            }
        });
        line(ui);
    }
    if p.checks_more {
        ui.text(l.t("pr_more_checks"))
            .w_fill()
            .muted()
            .text_size(12);
    }
    ui.text(l.t(p.merge_block().unwrap_or("pr_can_merge")))
        .w_fill()
        .text_size(12)
        .muted();
}
fn files(ui: &mut Ui<'_>, l: Lang, p: &Detail, d: &mut Draft) -> Option<Task> {
    let r = &mut d.review;
    r.draw_notes(ui, l);
    if let Some(i) = r.active {
        r.draw_file(ui, l, i);
    } else {
        ui.text(l.t("pr_files_hint")).w_fill().text_size(12).muted();
        for (i, f) in r.files.iter().enumerate() {
            if list_row(ui, &f.path, false, |ui| {
                f.list_label(ui, l, &f.path);
            }) {
                r.active = Some(i);
            }
        }
        if p.item.files == 0 {
            parts::empty(ui, I::Files, l.t("desk_no_changes"));
        }
        if r.files.len() < p.item.files {
            let label = l
                .t("pr_show_files")
                .replace("{n}", &(p.item.files - r.files.len()).to_string());
            if d.page >= 100 {
                ui.text(l.t("pr_large")).muted().w_fill();
            } else if ui.button(label).small().outline().clicked() {
                return Some(Task::Files(p.target.clone(), d.page + 1));
            }
        }
    }
    None
}

fn respond(ui: &mut Ui<'_>, l: Lang, p: &Detail, d: &mut Draft) -> Option<Write> {
    if p.item.state != ListKind::Open {
        parts::empty(ui, I::Info, l.t("pr_not_open"));
        return None;
    }
    identity(ui, &p.session.who);
    let mut items = vec![Op::Comment, Op::Review, Op::Approve, Op::RequestChanges];
    items.retain(|op| p.can(*op));
    if p.merge_block().is_none() {
        items.extend(p.session.methods.iter().copied().map(Op::Merge));
    }
    if !items.contains(&d.op) {
        d.op = Op::Comment;
    }
    let options = items
        .iter()
        .map(|op| (*op, l.t(op.label())))
        .collect::<Vec<_>>();
    ui.select(&mut d.op, &options)
        .w_fill()
        .aria_label(l.t("pr_action"));
    if let Some(reason) = p.merge_block() {
        ui.text(l.t(reason)).muted().text_size(12).w_fill();
    }
    d.review.draw_notes(ui, l);
    if !matches!(d.op, Op::Merge(_)) || !d.text.is_empty() {
        ui.textarea(&mut d.text)
            .multiline(4)
            .w_fill()
            .placeholder(l.t("pr_body"))
            .response();
    }
    let submission = d.submission(p);
    if let Err(key) = &submission {
        ui.text(l.t(key)).muted().text_size(12).w_fill();
    }
    if ui
        .button(l.t("pr_preview"))
        .primary()
        .disabled(submission.is_err())
        .clicked()
    {
        return submission.ok().map(Write::Submit);
    }
    None
}

fn confirmation(ui: &mut Ui<'_>, l: Lang, write: &Write) -> bool {
    let t = ui.theme();
    let (who, title, head, base, body) = match write {
        Write::Submit(s) => (
            &s.target.who,
            format!("{} · #{}", l.t(s.op.label()), s.target.number),
            &s.target.head,
            &s.target.base.name,
            &s.text,
        ),
        Write::Create(c, _) => (
            &c.who,
            format!(
                "{} · {}",
                l.t(if c.draft { "pr_draft" } else { "pr_create" }),
                c.title
            ),
            &c.branch,
            &c.base,
            &c.body,
        ),
    };
    identity(ui, who);
    parts::card(ui, |ui| {
        ui.text(&title).font_semibold().w_fill();
        ui.text(format!("{}  ←  {}", base, head.name))
            .text_size(13)
            .w_fill()
            .selectable();
        ui.text(&head.sha)
            .text_size(12)
            .w_fill()
            .muted()
            .selectable();
    });
    if !body.is_empty() {
        ui.text(body).w_fill().selectable();
    }
    if let Write::Submit(s) = write {
        for n in &s.notes {
            parts::card(ui, |ui| {
                ui.text(format!(
                    "{} · {} {}–{}",
                    n.path,
                    l.t(if n.side == "LEFT" { "pr_old" } else { "pr_new" }),
                    n.first,
                    n.last
                ))
                .text_size(12)
                .muted()
                .w_fill();
                ui.text(&n.body).w_fill().selectable();
            });
        }
    }
    let merge = matches!(
        write,
        Write::Submit(Submission {
            op: Op::Merge(_),
            ..
        })
    );
    ui.text(l.t(if merge {
        "pr_confirm_merge"
    } else {
        "pr_confirm_write"
    }))
    .text_color(if merge { t.danger } else { t.warning })
    .w_fill()
    .text_size(13);
    let button = ui.button(l.t("pr_submit"));
    (if merge {
        button.danger()
    } else {
        button.primary()
    })
    .clicked()
}

impl State {
    fn back(&mut self) {
        if self.confirmation.take().is_some() {
            return;
        }
        self.pull = None;
        self.create = None;
        self.draft = Draft::default();
        self.tab = Tab::Overview;
        self.discard = false;
    }
    fn show(&mut self, ui: &mut Ui<'_>, l: Lang) -> Option<Task> {
        let t = ui.theme();
        let open = || Task::List(ListKind::Open, None);
        if self.list.is_none() && self.pull.is_none() {
            if let Some(r) = &self.receipt {
                identity(ui, &r.who);
                parts::badge(ui, I::Check, parts::good(t), l.t("pr_done"));
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(format!("{} · #{}", l.t(r.key), r.number))
                        .w_fill()
                        .font_medium();
                    links(ui, l, &r.who, r.number)
                });
                if ui.button(l.t("desk_open")).outline().clicked() {
                    return Some(Task::Open(r.who.clone(), r.number));
                }
            } else {
                parts::card(ui, |ui| {
                    ui.text(l.t("pr_start")).font_semibold().w_fill();
                    ui.text(l.t("pr_help")).w_fill().muted().text_size(13);
                });
            }
            return ui.button(l.t("pr_load")).primary().clicked().then(open);
        };
        if self.pull.is_none() && self.create.is_none() {
            return listing(
                ui,
                l,
                self.list.as_ref()?,
                &mut self.search,
                &mut self.create,
            );
        }
        if self.discard {
            ui.text(l.t("pr_discard")).text_size(13).w_fill();
            ui.row().gap(6).children(|ui| {
                if ui.button(l.t("cancel")).ghost().clicked() {
                    self.discard = false;
                }
                if ui.button(l.t("pr_discard_yes")).danger().clicked() {
                    self.back();
                }
            });
            return None;
        }
        if ui
            .button(l.t("desk_return"))
            .small()
            .ghost()
            .icon(I::ArrowLeft)
            .clicked()
        {
            if self.confirmation.is_none()
                && (self.draft.dirty()
                    || self
                        .create
                        .as_ref()
                        .is_some_and(|c| !c.title.is_empty() || !c.body.is_empty()))
            {
                self.discard = true;
            } else {
                self.back();
            }
            return None;
        }
        if let Some(write) = &self.confirmation {
            if confirmation(ui, l, write) {
                return self.confirmation.take().map(Task::Write);
            }
            return None;
        }
        if let Some(create) = &mut self.create {
            return creation(ui, l, create);
        }
        let p = self.pull.as_ref()?;
        if header(ui, l, p) {
            if self.draft.dirty() {
                ui.toast(l.t("pr_unsaved"));
            } else {
                return Some(Task::Open(p.target.who.clone(), p.item.num));
            }
        }
        let options = [
            (Tab::Overview, l.t("pr_overview").into()),
            (Tab::Files, format!("{} {}", l.t("pr_files"), p.item.files)),
            (
                Tab::Checks,
                format!("{} {}", l.t("pr_checks"), p.checks.len()),
            ),
            (Tab::Respond, l.t("pr_respond").into()),
        ];
        if let Some(tab) = tabs(ui, &options, self.tab) {
            self.tab = tab;
            if tab == Tab::Files && self.draft.page == 0 && p.item.files > 0 {
                return Some(Task::Files(p.target.clone(), 1));
            }
            if tab == Tab::Respond
                && !self.draft.review.notes.is_empty()
                && self.draft.op == Op::Comment
            {
                self.draft.op = Op::Review;
            }
        }
        line(ui);
        match self.tab {
            Tab::Overview => overview(ui, l, p),
            Tab::Checks => checks(ui, l, p),
            Tab::Files => return files(ui, l, p, &mut self.draft),
            Tab::Respond => self.confirmation = respond(ui, l, p, &mut self.draft),
        }
        None
    }
}
impl Deck {
    pub(crate) fn pull_view(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        if self.studio.working() {
            parts::empty(ui, I::Clock, l.t("pr_busy"));
            ui.request_repaint_after(Duration::from_millis(160));
            return;
        }
        if self.studio.pulls.cwd != self.data.cwd {
            self.studio.pulls = State {
                cwd: self.data.cwd.clone(),
                ..Default::default()
            };
        }
        if let Some(task) = self.studio.pulls.show(ui, l) {
            self.run_pull_task(task)
        }
    }
}
