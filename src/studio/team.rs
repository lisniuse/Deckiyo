use super::*;
pub(super) mod include;
use super::{review::git, tools::Report};
#[derive(Default)]
pub(super) struct Team {
    pub trees: Vec<Tree>,
    pub(super) include: Option<include::Plan>,
    folder: PathBuf,
    branch: String,
    assign: BTreeMap<Agent, String>,
    ask: String,
    pub(super) confirm: Option<Change>,
    parent: Option<u64>,
}
#[derive(Clone)]
pub(super) struct Tree {
    path: PathBuf,
    branch: String,
    head: String,
    changes: Option<usize>,
    here: bool,
    managed: bool,
}
pub(super) struct Change {
    source: Tree,
    target: Tree,
    remove: bool,
}
impl Change {
    fn matches(&self, cwd: &Path, profile: &Path) -> Result<(), &'static str> {
        let mismatch = "desk_tree_changed";
        let current = trees(cwd)?;
        let same = |expected: &Tree| {
            current.iter().any(|t| {
                t.path == expected.path && t.branch == expected.branch && t.head == expected.head
            })
        };
        // The same commit can be checked out under a different branch. Pin both
        // refs as well as their commits, even when the user opens a subfolder.
        if !same(&self.source)
            || !same(&self.target)
            || (!self.remove && self.target.branch.is_empty())
            || !managed_dir(&self.source.path, profile)
            || same_dir(&self.source.path, &self.target.path)
            || !same_dir(&toplevel(cwd)?, &self.target.path)
            || !same_dir(&toplevel(&self.source.path)?, &self.source.path)
        {
            return Err(mismatch);
        }
        Ok(())
    }
}
fn trees(root: &Path) -> Result<Vec<Tree>, &'static str> {
    let data = git(root, &["worktree", "list", "--porcelain", "-z"])?;
    let mut list: Vec<Tree> = vec![];
    for line in data.split(|b| *b == 0) {
        let s = std::str::from_utf8(line).map_err(|_| "desk_git_error")?;
        if let Some(path) = s.strip_prefix("worktree ") {
            list.push(Tree {
                path: path.into(),
                branch: String::new(),
                head: String::new(),
                changes: None,
                here: false,
                managed: false,
            });
        } else if let Some(t) = list.last_mut() {
            if let Some(name) = s.strip_prefix("branch refs/heads/") {
                t.branch = name.into();
            }
            if let Some(id) = s.strip_prefix("HEAD ") {
                t.head = id.into();
            }
        }
    }
    Ok(list)
}
// Git resolves temporary-directory aliases (including /var on macOS and
// short Windows paths). Keep Git's original spelling when passing it back.
pub(super) fn same_dir(a: &Path, b: &Path) -> bool {
    a == b
        || a.canonicalize()
            .ok()
            .zip(b.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
}
fn toplevel(cwd: &Path) -> Result<PathBuf, &'static str> {
    let bytes = git(cwd, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(
        std::str::from_utf8(&bytes)
            .map_err(|_| "desk_git_error")?
            .trim_end_matches(['\r', '\n']),
    );
    if !root.is_absolute() {
        return Err("desk_git_error");
    }
    Ok(root)
}
fn managed_dir(path: &Path, profile: &Path) -> bool {
    let parent = profile.join("worktrees");
    tools::plain_dir(path)
        && tools::plain_dir(&parent)
        && path
            .parent()
            .is_some_and(|p| tools::plain_dir(p) && same_dir(p, &parent))
}
fn tree_status(root: &Path, profile: &Path) -> Result<Vec<Tree>, &'static str> {
    let mut list = trees(root)?;
    let checkout = toplevel(root)?;
    for tree in &mut list {
        tree.here = same_dir(&tree.path, &checkout);
        tree.managed = managed_dir(&tree.path, profile);
        if tree.path.is_dir() && tree.path.join(".git").exists() {
            tree.changes = git(
                &tree.path,
                &["status", "--porcelain=v1", "--untracked-files=all", "-z"],
            )
            .ok()
            .map(|raw| {
                raw.split(|b| *b == 0)
                    .filter(|row| !row.is_empty())
                    .scan(false, |skip, row| {
                        let count = !*skip;
                        *skip = count && row.iter().take(2).any(|b| matches!(b, b'R' | b'C'));
                        Some(usize::from(count))
                    })
                    .sum()
            });
        }
    }
    Ok(list)
}
fn safe_branch(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 62
        && s.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
        && s.as_bytes()[0].is_ascii_alphanumeric()
}
fn create(root: &Path, base: &Path, name: &str) -> Result<PathBuf, &'static str> {
    if !safe_branch(name) || !base.is_absolute() || !tools::plain_dir(base) {
        return Err("desk_branch_error");
    }
    let parent = base.join("worktrees");
    if !parent.exists() {
        fs::create_dir(&parent).map_err(|_| "desk_git_error")?;
    }
    if !tools::plain_dir(&parent)
        || parent
            .canonicalize()
            .map_err(|_| "desk_git_error")?
            .starts_with(root.canonicalize().map_err(|_| "desk_git_error")?)
    {
        return Err("desk_git_error");
    }
    let path = parent.join(format!("{}-{name}", history::now()));
    if path.try_exists().unwrap_or(true) {
        return Err("desk_git_error");
    }
    git(
        root,
        &[
            "worktree",
            "add",
            "-b",
            &format!("deckiyo/{name}"),
            "--",
            path.to_str().ok_or("desk_git_error")?,
            "HEAD",
        ],
    )?;
    Ok(path)
}
// A fresh index forces a content check even with stale stat caches or hidden paths.
fn verify_content(path: &Path, id: &str, remove: bool) -> Result<(), &'static str> {
    let uncertain = "tree_check_failed";
    let dir = tempfile::tempdir().map_err(|_| uncertain)?;
    let temp = dir.path().join("index");
    let run =
        |args: &[&str]| review::git_with_index(path, args, Some(&temp)).map_err(|_| uncertain);
    run(&["read-tree", id])?;
    if remove
        && run(&["ls-files", "--format=%(objectmode)", "-z"])?
            .split(|c| *c == 0)
            .any(|row| row == b"160000")
    {
        return Err("tree_has_submodule");
    }
    let mut args = vec![
        "status",
        "--porcelain=v1",
        "-z",
        "--ignore-submodules=none",
        "--untracked-files=all",
    ];
    if remove {
        args.push("--ignored");
    }
    if !run(&args)?.is_empty() {
        return Err("tree_hidden_edit");
    }
    Ok(())
}
fn change(cwd: &Path, profile: &Path, action: &Change) -> Result<Vec<Tree>, &'static str> {
    let mismatch = "desk_tree_changed";
    action.matches(cwd, profile)?;
    let tree = &action.source;
    let path = &tree.path;
    let head = tree.head.as_str();
    let remove = action.remove;
    let mut status = vec![
        "status",
        "--porcelain",
        "--ignore-submodules=none",
        "--untracked-files=all",
    ];
    if remove {
        status.push("--ignored");
    }
    if !tree.branch.starts_with("deckiyo/")
        || !safe_branch(&tree.branch[8..])
        || !head.bytes().all(|b| b.is_ascii_hexdigit())
        || head.len() < 40
        || !git(path, &status)?.is_empty()
    {
        return Err(mismatch);
    }
    if remove {
        git(cwd, &["merge-base", "--is-ancestor", head, "HEAD"]).map_err(|_| mismatch)?;
        verify_content(path, head, true)?;
        // Recheck ownership, checkout and branch after the potentially slow content scan.
        if !git(path, &status)?.is_empty() {
            return Err(mismatch);
        }
        action.matches(cwd, profile)?;
        git(
            cwd,
            &["worktree", "remove", "--", path.to_str().ok_or(mismatch)?],
        )?;
    } else {
        if !git(cwd, &["status", "--porcelain"])?.is_empty() {
            return Err(mismatch);
        }
        verify_content(&action.target.path, &action.target.head, false)?;
        verify_content(path, head, false)?;
        action.matches(cwd, profile)?;
        git(
            cwd,
            &[
                "merge",
                "--ff-only",
                "--no-overwrite-ignore",
                "--no-edit",
                head,
            ],
        )?;
    }
    tree_status(cwd, profile)
}
fn stamp(c: &Chat) -> String {
    c.turns
        .first()
        .map(|t| {
            if t.trace.tag.is_empty() {
                history::fingerprint(&format!(
                    "{}|{}|{}",
                    c.agent.name(),
                    c.cwd.display(),
                    t.prompt
                ))
            } else {
                t.trace.tag.clone()
            }
        })
        .unwrap_or_default()
}
pub(super) fn linked(c: &Chat, parent: &Link) -> bool {
    c.agent == parent.agent
        && match &parent.id {
            Some(id) => c.session.as_ref() == Some(id),
            None => stamp(c) == parent.stamp,
        }
}
fn parent(c: &Chat) -> Option<&Link> {
    c.turns.first()?.trace.parent.as_ref()
}
impl Deck {
    pub(super) fn list_trees(&mut self) {
        self.studio.team.trees.clear();
        self.studio.team.confirm = None;
        self.studio.team.include = None;
        let Some(profile) = self.file.clone() else {
            return;
        };
        self.background(false, move |cwd, l| {
            tree_status(&cwd, &profile)
                .map(Report::Trees)
                .map_err(|k| l.t(k).into())
        });
    }
    pub(super) fn tree_view(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        if self.workspaces.temporary(&self.data.cwd) {
            ui.text(l.t("desk_no_temp")).muted();
            return;
        }
        let Some(profile) = self.file.clone() else {
            return;
        };
        let busy = self.studio.working();
        let mut open = None;
        let mut create_now = false;
        let mut refresh = false;
        let team = &mut self.studio.team;
        ui.text(l.t("desk_tree_hint")).muted().w_fill();
        ui.row().w_fill().gap(8).children(|ui| {
            ui.text_input(&mut team.branch)
                .w_fill()
                .placeholder(l.t("desk_branch"))
                .response();
            create_now = ui
                .button(l.t("desk_add_tree"))
                .primary()
                .disabled(busy || !safe_branch(team.branch.trim()))
                .clicked();
            refresh = icon(ui, I::Refresh, l.t("desk_refresh"));
        });
        let scan = ui
            .button(l.t("tree_include_pick"))
            .ghost()
            .small()
            .disabled(busy)
            .clicked();
        if let Some(plan) = &mut team.include {
            plan.view(ui, l);
        }
        let mut change_now = None;
        if let Some(action) = &team.confirm {
            let color = ui.theme().warning;
            ui.text(format!(
                "{}\n{}  ·  {}   →   {}  ·  {}\n{}",
                l.t(if action.remove {
                    "desk_remove_warn"
                } else {
                    "desk_merge_warn"
                }),
                action.source.branch,
                state::short(&action.source.head, 9),
                if action.target.branch.is_empty() {
                    l.t("desk_detached")
                } else {
                    &action.target.branch
                },
                state::short(&action.target.head, 9),
                action.source.path.display()
            ))
            .w_fill()
            .text_color(color);
            ui.row().gap(6).children(|ui| {
                if ui.button(l.t("cancel")).ghost().clicked() {
                    team.confirm = None;
                }
                if ui
                    .button(l.t("desk_confirm"))
                    .danger()
                    .disabled(busy)
                    .clicked()
                {
                    change_now = team.confirm.take();
                }
            });
        }
        let target = team.trees.iter().find(|t| t.here);
        for tree in &team.trees {
            let here = tree.here;
            let t = ui.theme();
            parts::card(ui, |ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.icon(I::SplitView).size(16).text_color(t.ring);
                    ui.text(if tree.branch.is_empty() {
                        l.t("desk_detached")
                    } else {
                        &tree.branch
                    })
                    .font_semibold()
                    .w_fill()
                    .truncate();
                    if here {
                        parts::badge(ui, I::Check, t.ring, l.t("desk_current"));
                    }
                    ui.text(state::short(&tree.head, 9))
                        .mono()
                        .muted()
                        .text_size(12);
                });
                ui.text(tree.path.to_string_lossy())
                    .w_fill()
                    .selectable()
                    .muted()
                    .text_size(13);
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    match tree.changes {
                        Some(0) => parts::badge(ui, I::Check, parts::good(t), l.t("desk_clean")),
                        Some(n) => parts::badge(
                            ui,
                            I::Edit,
                            t.ring,
                            &l.t("desk_changes").replace("{n}", &n.to_string()),
                        ),
                        None => parts::badge(ui, I::Info, t.muted_foreground, l.t("desk_unknown")),
                    }
                    ui.spacer();
                    if !here
                        && tree.managed
                        && tree.branch.starts_with("deckiyo/")
                        && let Some(target) = target
                    {
                        for (key, remove) in [("desk_ff", false), ("desk_remove_tree", true)] {
                            if ui
                                .button(l.t(key))
                                .small()
                                .outline()
                                .disabled(busy || (!remove && target.branch.is_empty()))
                                .clicked()
                            {
                                team.confirm = Some(Change {
                                    source: tree.clone(),
                                    target: target.clone(),
                                    remove,
                                });
                            }
                        }
                    }
                    if ui
                        .button(l.t("desk_open"))
                        .small()
                        .outline()
                        .disabled(here || busy)
                        .clicked()
                    {
                        open = Some(tree.path.clone());
                    }
                });
            });
        }
        if let Some(path) = open {
            self.start_at(path);
            ui.close_dialog(ID);
        } else if let Some(action) = change_now {
            let roots = vec![action.source.path.clone(), action.target.path.clone()];
            self.background_in(true, roots, move |cwd, l| {
                change(&cwd, &profile, &action)
                    .map(Report::Trees)
                    .map_err(|k| l.t(k).into())
            });
        } else if create_now {
            let name = team.branch.trim().to_owned();
            let plan = team.include.take().unwrap_or_default();
            self.background(true, move |cwd, l| plan.create(&cwd, &profile, &name, l));
        } else if scan {
            team.include = None;
            self.background(false, |cwd, l| {
                include::Plan::scan(&cwd)
                    .map(Report::Include)
                    .map_err(|key| l.t(key).into())
            });
        } else if refresh {
            self.list_trees();
        }
    }
    pub(crate) fn branch_dialog(&mut self, pos: usize, ui: &mut Ui<'_>) {
        self.open_desk(ui, Page::Team);
        self.studio.selecting = Some(pos);
    }
    pub(super) fn anchor(&mut self, i: usize, pos: usize, team: bool) -> Link {
        let c = &mut self.data.chats[i];
        if c.turns[0].trace.tag.is_empty() {
            c.turns[0].trace.tag = format!("{}-{}", history::now(), c.live.id);
        }
        Link {
            agent: c.agent,
            id: c.session.clone(),
            turn: pos,
            stamp: stamp(c),
            team,
        }
    }
    pub(super) fn branch_chat(
        &mut self,
        i: usize,
        pos: usize,
        question: String,
    ) -> Result<(), String> {
        let l = self.data.lang;
        let source = &self.data.chats[i];
        let Some(selected) = source.turns.get(pos) else {
            return Err(l.t("desk_choose").into());
        };
        let active = source.live.run.is_some() && pos + 1 == source.turns.len();
        if !active && selected.answer.is_empty() {
            return Err(l.t("desk_choose").into());
        }
        let mut turns = source.turns[..=pos].to_vec();
        if active {
            // Only the initial request is stable until the parent settles.
            turns[pos] = Turn {
                prompt: crate::attachments::user_text(selected).to_owned(),
                model: selected.model.clone(),
                completed_ms: Some(chrono::Utc::now().timestamp_millis()),
                ..Default::default()
            };
        }
        if crate::rewind::context(&turns).is_none() {
            return Err(l.t("rewind_large").into());
        }
        for t in &mut turns {
            t.trace.parent = None;
            t.trace.tag.clear();
            t.trace.inherited = true;
            t.rewind_id = None;
            t.continuation = None;
            for file in &mut t.attachments {
                *file = file
                    .fork(&self.uploads)
                    .map_err(|_| l.t("attachment_failed"))?;
            }
        }
        turns[pos].continuation = Some(crate::rewind::Continuation::Context);
        turns[0].trace.parent = Some(self.anchor(i, pos, false));
        let c = &self.data.chats[i];
        let mut child = Chat {
            agent: c.agent,
            title: format!("{} · {}", c.title, l.t("rewind_branch")),
            external: false,
            local_pin: false,
            cwd: c.cwd.clone(),
            session: None,
            stamp: history::now(),
            provider: c.provider.clone(),
            turns,
            live: Default::default(),
        };
        child.live.effort = self.effort;
        child.live.origin = c.live.origin.clone();
        child.live.draft = question;
        let model = self.data.model.clone();
        self.data.chats.push(child);
        self.switch(Some(self.data.chats.len() - 1));
        self.data.model = model;
        self.search.invalidate();
        self.save();
        self.flush_drafts();
        Ok(())
    }
    pub(super) fn dispatch_team(&mut self, i: usize, assign: BTreeMap<Agent, String>) {
        let l = self.data.lang;
        let root = self.data.chats[i].live.id;
        let link = self.anchor(i, self.data.chats[i].turns.len() - 1, true);
        let mut failed = vec![];
        for (a, prompt) in assign {
            if prompt.trim().is_empty() || !self.agent_available(a) {
                continue;
            }
            let idx = self
                .data
                .chats
                .iter()
                .position(|c| c.live.id == root)
                .unwrap();
            if self.selected != Some(idx) {
                self.switch(Some(idx));
            }
            self.switch(None);
            self.select_agent(a);
            let prior = self.take_draft();
            self.mode_override = Some(Mode::Read);
            self.draft = prompt;
            self.send();
            if self.current_run().is_some() {
                self.data.chats[0].turns[0].trace.parent = Some(link.clone());
                if !prior.0.is_empty() || !prior.1.is_empty() {
                    self.new_drafts.insert((a, self.data.cwd.clone()), prior);
                }
                self.studio.team.assign.remove(&a);
            } else {
                failed.push(a.name());
                (self.draft, self.files) = prior;
            }
        }
        self.visit_chat(root, None);
        if !failed.is_empty() {
            self.notice = format!("{}  {}", l.t("desk_failure"), failed.join(", "));
        }
        self.save();
        self.flush_drafts();
    }
    pub(super) fn team_view(&mut self, ui: &mut Ui<'_>) {
        let Some(i) = self.selected else {
            ui.text(self.data.lang.t("desk_choose")).muted();
            return;
        };
        let l = self.data.lang;
        let c = &self.data.chats[i];
        if c.turns.is_empty() {
            ui.text(l.t("desk_choose")).muted();
            return;
        }
        let id = c.live.id;
        let count = c
            .turns
            .len()
            .saturating_sub(usize::from(c.live.run.is_some()));
        let mut visit = None;
        let mut collect = String::new();
        let mut fork = false;
        let mut launch = false;
        let pos = self
            .studio
            .selecting
            .unwrap_or_else(|| c.turns.len().saturating_sub(1));
        if let Some(p) = parent(c)
            && let Some(source) = self.data.chats.iter().find(|s| linked(s, p))
            && ui
                .button(format!("{} · {}", l.t("desk_parent"), source.title))
                .icon(I::ArrowLeft)
                .ghost()
                .clicked()
        {
            visit = Some((source.live.id, p.turn));
        }
        let team = &mut self.studio.team;
        if team.parent != Some(id) {
            team.assign.clear();
            team.ask.clear();
            team.parent = Some(id);
            team.folder = c.cwd.clone();
        }
        ui.text(l.t("desk_side")).font_semibold();
        ui.text(l.t("rewind_portable"))
            .text_size(12)
            .muted()
            .w_fill();
        if let Some(turn) = c.turns.get(pos) {
            if pos >= count {
                ui.text(l.t("desk_side_running"))
                    .text_size(12)
                    .muted()
                    .w_fill();
            }
            ui.text(format!(
                "{} · {}",
                pos + 1,
                state::short(
                    if pos >= count {
                        &turn.prompt
                    } else {
                        &turn.answer
                    },
                    120
                )
            ))
            .w_fill()
            .truncate();
            ui.textarea(&mut team.ask)
                .multiline(2)
                .placeholder(l.t("desk_question"))
                .w_fill()
                .response();
            fork = ui
                .button(l.t("desk_fork"))
                .primary()
                .disabled(pos < count && turn.answer.is_empty())
                .clicked();
        }
        let children = self
            .data
            .chats
            .iter()
            .filter_map(|child| {
                let p = parent(child)?;
                linked(c, p).then_some((child, p))
            })
            .collect::<Vec<_>>();
        if !children.is_empty() {
            parts::heading(ui, l.t("desk_branches"), children.len());
            parts::card(ui, |ui| {
                let t = ui.theme();
                ui.row().items_center().gap(8).w_fill().children(|ui| {
                    ui.image(c.agent.icon(t.is_dark())).size(16, 16);
                    ui.text(&c.title).font_semibold().truncate().w_fill();
                });
                for (child, p) in children {
                    let status = if child.live.run.is_some() {
                        crate::activity::Status::Running
                    } else if child
                        .turns
                        .last()
                        .is_some_and(|turn| !turn.error.is_empty())
                    {
                        crate::activity::Status::Failed
                    } else if child
                        .turns
                        .last()
                        .is_some_and(|turn| !turn.answer.is_empty())
                    {
                        crate::activity::Status::Success
                    } else {
                        crate::activity::Status::Unknown
                    };
                    let title = format!(
                        "{} · {} · {}",
                        child.agent.name(),
                        child.title,
                        l.t(parts::status_key(status))
                    );
                    ui.row()
                        .pl(16)
                        .w_fill()
                        .gap(4)
                        .items_center()
                        .children(|ui| {
                            ui.icon(I::SplitView)
                                .size(13)
                                .text_color(t.muted_foreground);
                            if view::list_row(ui, &title, false, |ui| {
                                ui.image(child.agent.icon(t.is_dark())).size(16, 16);
                                ui.text(child.agent.name()).w(96).text_size(13).truncate();
                                ui.text(&child.title).text_size(13).w_fill().truncate();
                                if let Some(turn) = child.turns.last()
                                    && !turn.trace.plan.is_empty()
                                {
                                    let plan = &turn.trace.plan;
                                    let done = plan.iter().filter(|x| x.1 == 2).count();
                                    ui.text(format!("{done}/{}", plan.len()))
                                        .muted()
                                        .text_size(12);
                                }
                                if child
                                    .live
                                    .run
                                    .as_ref()
                                    .is_some_and(|r| !r.questions.is_empty())
                                {
                                    parts::badge(ui, I::Clock, t.warning, l.t("desk_pending"));
                                } else {
                                    parts::status(ui, status, l);
                                }
                            }) {
                                visit = Some((child.live.id, child.turns.len().saturating_sub(1)));
                            }
                        });
                    if p.team
                        && child.live.run.is_none()
                        && let Some(t) = child.turns.last()
                        && t.error.is_empty()
                    {
                        collect.push_str(&format!(
                            "\n\n[{}]\n{}",
                            child.agent.name(),
                            state::short(&t.answer, 6000)
                        ));
                    }
                }
            });
        }
        let gather = !collect.is_empty() && ui.button(l.t("desk_collect")).outline().clicked();
        line(ui);
        if !self.workspaces.temporary(&c.cwd) {
            ui.text(l.t("desk_dispatch")).font_semibold();
            ui.text(l.t("desk_team_help"))
                .muted()
                .text_size(13)
                .w_fill();
            if !Agent::ALL
                .into_iter()
                .any(|a| a.features().team && self.agent_available(a))
            {
                ui.text(l.t("desk_missing_peer")).muted().w_fill();
            }
            for a in Agent::ALL {
                if !a.features().team || !self.agent_available(a) {
                    continue;
                }
                parts::card(ui, |ui| {
                    ui.row().items_center().w_fill().gap(9).children(|ui| {
                        ui.image(a.icon(ui.theme().is_dark())).size(18, 18);
                        ui.text(a.name()).font_medium().w(105);
                        ui.text_input(self.studio.team.assign.entry(a).or_default())
                            .placeholder(l.t("desk_task"))
                            .w_fill()
                            .response();
                    });
                    if a == Agent::Muse {
                        ui.text(l.t("muse_ask_hint")).muted().text_size(12).w_fill();
                    }
                });
            }
            launch = ui
                .button(l.t("desk_launch"))
                .primary()
                .disabled(
                    self.studio
                        .team
                        .assign
                        .values()
                        .all(|p| p.trim().is_empty())
                        || self.studio.working()
                        || self.rewind.applying(),
                )
                .clicked();
        }
        if let Some((id, n)) = visit {
            self.visit_chat(id, Some(n));
            ui.close_dialog(ID);
        } else if gather {
            self.append_draft(&format!("{}{}", l.t("desk_collect_prompt"), collect));
            ui.close_dialog(ID);
        } else if fork {
            let question = self.studio.team.ask.clone();
            match self.branch_chat(i, pos, question) {
                Ok(()) => ui.close_dialog(ID),
                Err(e) => self.studio.note = e,
            }
        } else if launch {
            self.dispatch_team(i, self.studio.team.assign.clone());
            ui.close_dialog(ID);
        }
    }
}

#[test]
fn worktree_create_review_merge_clean_and_remove() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let base = root.join("..").join("app");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&base).unwrap();
    git(&root, &["init", "-q"]).unwrap();
    git(&root, &["config", "--local", "core.autocrlf", "false"]).unwrap();
    let commit = |cwd: &Path| {
        git(cwd, &["add", "--", "demo.txt"]).unwrap();
        git(
            cwd,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "test: fixture",
            ],
        )
        .unwrap();
    };
    fs::write(root.join("demo.txt"), "first\n").unwrap();
    fs::write(root.join(".gitignore"), "settings.env\n").unwrap();
    git(&root, &["add", "--", ".gitignore"]).unwrap();
    commit(&root);
    assert!(create(&root, &base, "../unsafe").is_err());
    let branch = create(&root, &base, "isolated").unwrap();
    let plan = |remove| {
        let trees = trees(&root).unwrap();
        let at = |p: &Path| trees.iter().find(|t| same_dir(&t.path, p)).unwrap().clone();
        Change {
            source: at(&branch),
            target: at(&root),
            remove,
        }
    };
    let old = plan(true);
    let stale = plan(false);
    let fake = git(&root, &["rev-parse", "HEAD"]).unwrap();
    let id = std::str::from_utf8(&fake).unwrap().trim();
    git(
        &branch,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{id},vendor"),
        ],
    )
    .unwrap();
    let index = git(&branch, &["write-tree"]).unwrap();
    let tree = std::str::from_utf8(&index).unwrap().trim();
    assert_eq!(
        verify_content(&branch, tree, true),
        Err("tree_has_submodule")
    );
    git(&branch, &["update-index", "--force-remove", "vendor"]).unwrap();
    let registered = tree_status(&root, &base).unwrap();
    assert_eq!(registered.iter().filter(|t| t.here).count(), 1);
    assert_eq!(registered.iter().filter(|t| t.managed).count(), 1);
    let listed = &registered.iter().find(|t| t.managed).unwrap().path;
    assert!(same_dir(listed, &branch));
    assert!(!managed_dir(listed, &root));
    assert!(
        tree_status(&root, &base)
            .unwrap()
            .iter()
            .all(|t| t.changes == Some(0))
    );
    for (flag, clear) in [
        ("--assume-unchanged", "--no-assume-unchanged"),
        ("--skip-worktree", "--no-skip-worktree"),
    ] {
        git(&branch, &["update-index", flag, "--", "demo.txt"]).unwrap();
        fs::write(branch.join("demo.txt"), "other\n").unwrap();
        assert!(
            git(&branch, &["status", "--porcelain", "--ignored"])
                .unwrap()
                .is_empty()
        );
        assert_eq!(change(&root, &base, &old).err(), Some("tree_hidden_edit"));
        assert_eq!(
            fs::read_to_string(branch.join("demo.txt")).unwrap(),
            "other\n"
        );
        git(&branch, &["update-index", clear, "--", "demo.txt"]).unwrap();
        fs::write(branch.join("demo.txt"), "first\n").unwrap();
    }
    fs::write(branch.join("demo.txt"), "second\n").unwrap();
    assert_eq!(
        fs::read_to_string(root.join("demo.txt")).unwrap(),
        "first\n"
    );
    assert_eq!(
        tree_status(&root, &base)
            .unwrap()
            .into_iter()
            .find(|t| same_dir(&t.path, &branch))
            .unwrap()
            .changes,
        Some(1)
    );
    assert!(change(&root, &base, &old).is_err());
    commit(&branch);
    fs::write(branch.join("settings.env"), "fixture").unwrap();
    assert!(change(&root, &base, &stale).is_err());
    let merge = plan(false);
    let remove = plan(true);
    assert!(change(&root, &base, &remove).is_err());
    git(&root, &["checkout", "-b", "other-target"]).unwrap();
    assert_eq!(
        change(&root, &base, &merge).err(),
        Some("desk_tree_changed")
    );
    assert_eq!(git(&root, &["rev-parse", "HEAD"]).unwrap(), fake);
    git(&root, &["checkout", "-"]).unwrap();
    git(&branch, &["branch", "-m", "deckiyo/renamed"]).unwrap();
    assert_eq!(
        change(&root, &base, &merge).err(),
        Some("desk_tree_changed")
    );
    git(&branch, &["branch", "-m", "deckiyo/isolated"]).unwrap();
    git(&root, &["update-index", "--assume-unchanged", "demo.txt"]).unwrap();
    fs::write(root.join("demo.txt"), "same!\n").unwrap();
    assert_eq!(change(&root, &base, &merge).err(), Some("tree_hidden_edit"));
    assert_eq!(fs::read(root.join("demo.txt")).unwrap(), b"same!\n");
    git(
        &root,
        &["update-index", "--no-assume-unchanged", "demo.txt"],
    )
    .unwrap();
    fs::write(root.join("demo.txt"), "first\n").unwrap();
    let nested = root.join("subdirectory");
    fs::create_dir(&nested).unwrap();
    assert!(
        tree_status(&nested, &base)
            .unwrap()
            .iter()
            .any(|t| t.here && same_dir(&t.path, &root))
    );
    assert_eq!(change(&nested, &base, &merge).unwrap().len(), 2);
    assert_eq!(
        fs::read_to_string(root.join("demo.txt")).unwrap(),
        "second\n"
    );
    let fresh_remove = plan(true);
    assert!(change(&root, &base, &fresh_remove).is_err());
    assert_eq!(
        fs::read_to_string(branch.join("settings.env")).unwrap(),
        "fixture"
    );
    fs::remove_file(branch.join("settings.env")).unwrap();
    assert_eq!(
        change(&root, &base, &remove).err(),
        Some("desk_tree_changed")
    );
    assert!(branch.exists());
    assert_eq!(change(&root, &base, &fresh_remove).unwrap().len(), 1);
    assert!(!branch.exists());
    assert!(root.is_dir());
}

#[test]
fn worktree_worker_reserves_both_roots_against_overlapping_chat_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let mut a = super::tests::sample(tmp.path());
    let target = a.data.cwd.clone();
    let source = tmp.path().join("other");
    for p in [&source, &target] {
        fs::create_dir_all(p.join("nested")).unwrap();
        fs::create_dir_all(p.join("sibling")).unwrap();
    }
    a.data.cwd = target.join("nested");
    let roots = vec![source.clone(), target.clone()];
    let (job, _events, _) = crate::engine::Job::simulated();
    a.data.chats[0].live.run = Some(crate::state::RunningTurn::new(job, None));
    for p in [&source, &target] {
        a.data.chats[0].cwd = p.join("sibling");
        a.background_in(true, roots.clone(), |_, _| panic!("conflicting work"));
        assert!(a.studio.worker.is_none());
    }
    a.data.chats[0].live.run = None;
    a.background_in(true, roots, |_, _| Ok(Report::Trees(vec![])));
    assert!(a.studio.worker.is_some());
    for p in [&source, &target] {
        assert!(a.maintenance_busy(p));
        assert!(a.maintenance_busy(&p.join("sibling")));
    }
    assert!(a.maintenance_busy(tmp.path()));
    assert!(a.maintenance_busy(&tmp.path().join("project/../other/sibling")));
    assert!(!a.maintenance_busy(&tmp.path().join("unrelated")));
    assert!(!a.maintenance_busy(&tmp.path().join("other-project")));
    a.data.cwd = source.join("nested");
    a.draft = "draft held while the checkout is in use".into();
    a.send();
    assert_eq!(a.notice, a.data.lang.t("rewind_files_busy"));
    assert!(!a.draft.is_empty());
    assert!(a.data.chats.iter().all(|c| c.live.run.is_none()));
    let start = Instant::now();
    while a.studio.working() {
        assert!(start.elapsed() < Duration::from_secs(5));
        a.poll_desk_worker();
        thread::yield_now();
    }
    assert!(!a.maintenance_busy(&source));
    assert!(!a.maintenance_busy(&target));
}
