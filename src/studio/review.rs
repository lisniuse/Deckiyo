use super::*;
use std::io::Read;
use std::process::Stdio;
pub(super) fn git(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, &'static str> {
    git_with_index(cwd, args, None)
}
pub(super) fn git_with_index(
    cwd: &Path,
    args: &[&str],
    index: Option<&Path>,
) -> Result<Vec<u8>, &'static str> {
    let err = "desk_git_error";
    let mut cmd = crate::engine::command(Path::new("git"));
    cmd.current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("GIT_PAGER", "cat");
    for key in [
        "GIT_DIR",
        "GIT_INDEX_FILE",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_EXTERNAL_DIFF",
    ] {
        cmd.env_remove(key);
    }
    if let Some(index) = index {
        cmd.env("GIT_INDEX_FILE", index).args([
            "-c",
            "core.splitIndex=false",
            "-c",
            "core.sparseCheckout=false",
            "-c",
            "core.ignorestat=false",
            "-c",
            "index.sparse=false",
        ]);
    }
    cmd.args([
        "-c",
        "core.hooksPath=",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "color.ui=false",
    ])
    .args(args);
    let mut child = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| err)?;
    let mut pipe = child.stdout.take().ok_or(err)?;
    let reader = thread::spawn(move || {
        let mut data = vec![];
        (&mut pipe)
            .take(4 * 1024 * 1024 + 1)
            .read_to_end(&mut data)
            .map(|_| data)
    });
    let start = Instant::now();
    let success = loop {
        if let Ok(Some(status)) = child.try_wait() {
            break status.success();
        }
        if start.elapsed() > Duration::from_secs(45) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(err);
        }
        thread::sleep(Duration::from_millis(12));
    };
    let bytes = reader.join().map_err(|_| err)?.map_err(|_| err)?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err("desk_big");
    }
    if !success {
        return Err(err);
    }
    Ok(bytes)
}
#[derive(Default)]
pub(super) struct Review {
    pub cwd: PathBuf,
    files: Vec<Diff>,
    active: Option<usize>,
    selected: Option<(usize, usize)>,
    text: String,
    notes: Vec<Note>,
    checkpoint: bool,
    more: bool,
    folded: std::collections::BTreeSet<String>,
}
struct Note {
    file: usize,
    range: String,
    comment: String,
    line: usize,
}
struct Diff {
    path: String,
    added: usize,
    removed: usize,
    lines: Vec<Row>,
}
struct Row {
    old: Option<usize>,
    new: Option<usize>,
    n: usize,
    body: String,
}
impl Diff {
    fn new(path: String) -> Self {
        Self {
            path,
            added: 0,
            removed: 0,
            lines: vec![],
        }
    }
    fn push(&mut self, n: usize, s: &str) {
        self.push_line(n, n, s);
    }
    fn push_line(&mut self, old: usize, new: usize, s: &str) {
        let n = if s.starts_with('-') { old } else { new };
        self.added += usize::from(s.starts_with('+'));
        self.removed += usize::from(s.starts_with('-'));
        if self.lines.len() < 5000 {
            self.lines.push(Row {
                old: (old != 0 && !s.starts_with('+')).then_some(old),
                new: (new != 0 && !s.starts_with('-')).then_some(new),
                n,
                body: state::short(s, 1600),
            });
        }
    }
}
fn parse(body: &str) -> Vec<Diff> {
    let mut files = vec![];
    let mut old = 0;
    let mut new = 0;
    let mut hunk = false;
    for line in body.lines() {
        if let Some(header) = line.strip_prefix("diff --git ") {
            files.push(Diff::new(
                header.split_once(" b/").map_or(header, |(_, b)| b).into(),
            ));
            hunk = false;
            continue;
        }
        let Some(f) = files.last_mut() else { continue };
        if line.starts_with("@@ ") {
            let mut positions = line.split_whitespace().skip(1).map(|s| {
                s.trim_start_matches(['-', '+'])
                    .split(',')
                    .next()
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or_default()
            });
            old = positions.next().unwrap_or_default();
            new = positions.next().unwrap_or_default();
            hunk = true;
            f.push(0, line);
        } else if hunk {
            if line.starts_with('-') {
                f.push_line(old, new, line);
                old += 1
            } else if line.starts_with('+') {
                f.push_line(old, new, line);
                new += 1
            } else if line.starts_with(' ') {
                f.push_line(old, new, line);
                new += 1;
                old += 1;
            }
        } else if line.starts_with("Binary ") || line.starts_with("rename ") {
            f.push(0, line);
        }
    }
    files
}
fn git_review(cwd: &Path) -> Result<Review, &'static str> {
    let mut args = vec![
        "diff",
        "--relative",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--unified=3",
    ];
    let head = git(cwd, &["rev-parse", "--verify", "HEAD"]).is_ok();
    if head {
        args.push("HEAD");
    }
    args.push("--");
    let mut files = parse(&String::from_utf8_lossy(&git(cwd, &args)?));
    if !head {
        files.extend(parse(&String::from_utf8_lossy(&git(
            cwd,
            &[
                "diff",
                "--cached",
                "--relative",
                "--no-ext-diff",
                "--no-textconv",
            ],
        )?)));
    }
    let paths = git(cwd, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let mut more = false;
    let mut budget = 2_000_000usize;
    for raw in paths.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        if files.len() >= 200 {
            more = true;
            break;
        }
        let Ok(name) = std::str::from_utf8(raw) else {
            continue;
        };
        let path = cwd.join(name);
        let mut f = Diff::new(name.into());
        if name.split('/').all(|s| !s.starts_with('.') && s != "..")
            && fs::symlink_metadata(&path)
                .is_ok_and(|m| m.is_file() && m.len() <= budget.min(256 * 1024) as u64)
            && path
                .canonicalize()
                .ok()
                .zip(cwd.canonicalize().ok())
                .is_some_and(|(p, d)| p.starts_with(d))
            && let Ok(text) = fs::read_to_string(path)
            && !text.contains('\0')
        {
            budget = budget.saturating_sub(text.len());
            for (i, s) in text.lines().enumerate() {
                f.push(i + 1, &format!("+{s}"));
            }
        }
        files.push(f);
    }
    Ok(Review {
        cwd: cwd.into(),
        files,
        more,
        ..Default::default()
    })
}
fn checkpoint_review(dir: &Path, cwd: &Path, id: String) -> Result<Review, &'static str> {
    let mut files = vec![];
    for pair in crate::rewind::files::review(dir, cwd, id)? {
        let mut f = Diff::new(pair.path.to_string_lossy().into_owned());
        let a = pair.before.lines().collect::<Vec<_>>();
        let b = pair.after.lines().collect::<Vec<_>>();
        let start = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
        let end = a[start..]
            .iter()
            .rev()
            .zip(b[start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        for (i, s) in a.iter().enumerate().take(a.len() - end).skip(start) {
            f.push(i + 1, &format!("-{s}"));
        }
        for (i, s) in b.iter().enumerate().take(b.len() - end).skip(start) {
            f.push(i + 1, &format!("+{s}"));
        }
        files.push(f);
    }
    Ok(Review {
        cwd: cwd.into(),
        files,
        checkpoint: true,
        ..Default::default()
    })
}
impl Review {
    fn note(&self, index: usize, line: usize) -> Option<Note> {
        let f = self.files.get(index)?;
        let r = f.lines.get(line)?;
        if self.text.trim().is_empty() || r.n == 0 {
            return None;
        }
        Some(Note {
            file: index,
            range: format!("{}:{}\n{}", f.path, r.n, r.body),
            line,
            comment: self.text.trim().to_owned(),
        })
    }
    fn prompt(&self, l: Lang) -> String {
        let mut body = l.t("desk_review_prompt").to_owned();
        for (i, n) in self.notes.iter().enumerate() {
            body.push_str(&format!("\n\n{}. {}\n{}", i + 1, n.range, n.comment));
        }
        body
    }
}
impl Deck {
    pub(crate) fn studio_review_turn(&mut self, idx: usize, ui: &mut Ui<'_>) {
        self.studio.selecting = Some(idx);
        self.open_desk(ui, Page::Review);
    }
    pub(super) fn review_changes(&mut self) {
        let checkpoint = self
            .studio
            .selecting
            .take()
            .and_then(|i| self.current()?.turns.get(i)?.checkpoint.clone())
            .filter(|id| id != "none");
        if self.studio.reviews.cwd == self.data.cwd && !self.studio.reviews.notes.is_empty() {
            self.studio.note = self.data.lang.t("desk_existing").into();
            return;
        }
        self.studio.reviews = Default::default();
        let dir = self.file.clone();
        self.background(false, move |cwd, l| {
            let report = if let (Some(dir), Some(id)) = (dir, checkpoint) {
                checkpoint_review(&dir, &cwd, id)
            } else {
                git_review(&cwd)
            };
            report
                .map(tools::Report::Review)
                .map_err(|key| l.t(key).into())
        });
    }
    pub(super) fn review_view(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        let t = ui.theme();
        let busy = self.studio.working();
        let r = &mut self.studio.reviews;
        let mut send = false;
        let mut refresh = false;
        ui.row().gap(7).w_fill().items_center().children(|ui| {
            ui.text(format!(
                "{} · {}",
                l.t(if r.checkpoint {
                    "desk_snapshot"
                } else {
                    "desk_git"
                }),
                r.files.len()
            ))
            .w_fill()
            .font_medium();
            refresh = ui
                .button(l.t("desk_refresh"))
                .icon(I::Refresh)
                .small()
                .outline()
                .disabled(busy || !r.notes.is_empty())
                .clicked();
            send = ui
                .button(format!("{} ({})", l.t("desk_feedback"), r.notes.len()))
                .primary()
                .small()
                .disabled(r.notes.is_empty() || r.cwd != self.data.cwd)
                .clicked();
        });
        if r.active.is_none() && !r.files.is_empty() {
            let plus = r.files.iter().map(|f| f.added).sum::<usize>();
            let minus = r.files.iter().map(|f| f.removed).sum::<usize>();
            ui.row()
                .gap(10)
                .w_fill()
                .px(12)
                .py(10)
                .rounded(9)
                .bg(crate::chrome::panel_fill(t))
                .children(|ui| {
                    ui.icon(I::FolderOpen)
                        .size(17)
                        .text_color(t.muted_foreground);
                    ui.text(state::name(&r.cwd)).w_fill().truncate();
                    ui.text(format!("+{plus}"))
                        .text_color(parts::good(t))
                        .font_semibold();
                    ui.text(format!("−{minus}"))
                        .text_color(t.danger)
                        .font_semibold();
                });
        }
        if r.more {
            ui.text(l.t("desk_big")).text_color(t.warning);
        }
        let mut remove = None;
        for (i, n) in r.notes.iter().enumerate() {
            ui.row().w_fill().gap(6).children(|ui| {
                ui.text(format!("{} · {}", r.files[n.file].path, n.comment))
                    .w_fill()
                    .truncate();
                if icon(ui, I::Trash, l.t("delete")) {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            r.notes.remove(i);
        }
        if let Some(active) = r.active {
            if ui
                .button(l.t("desk_return"))
                .icon(I::ArrowLeft)
                .ghost()
                .clicked()
            {
                r.active = None;
                r.selected = None;
            }
            let f = &r.files[active];
            ui.text(&f.path).font_semibold().w_fill().selectable();
            if f.lines.is_empty() {
                ui.text(l.t("desk_binary")).muted();
            }
            if f.lines.len() >= 5000 {
                ui.text(l.t("desk_big")).muted();
            }
            let width = (ui.window_size().0 - 48.).min(1020.)
                - if ui.window_size().0 < 798. {
                    105.
                } else {
                    235.
                };
            if let Some((idx, ln)) = r.selected
                && idx == active
            {
                ui.text(format!(
                    "L{}  ·  {}",
                    f.lines[ln].n,
                    state::short(&f.lines[ln].body, 90)
                ))
                .muted()
                .w_fill();
                ui.textarea(&mut r.text)
                    .multiline(2)
                    .w_fill()
                    .placeholder(l.t("desk_note"))
                    .response();
                if ui
                    .button(l.t("desk_save_note"))
                    .outline()
                    .disabled(r.text.trim().is_empty())
                    .clicked()
                    && let Some(note) = r.note(active, ln)
                {
                    r.notes.push(note);
                    r.text.clear();
                    r.selected = None;
                }
            }
            let height = (ui.window_size().1 - 370.).clamp(146., 386.);
            ui.list(f.lines.len())
                .w(width)
                .h(height)
                .row_height(27.)
                .show(|ui, i| {
                    let row = &f.lines[i];
                    let tint = if row.body.starts_with('+') {
                        parts::good(t)
                    } else if row.body.starts_with('-') {
                        t.danger
                    } else if row.n == 0 {
                        t.ring
                    } else {
                        t.muted_foreground
                    };
                    let noted = r.notes.iter().any(|n| n.file == active && n.line == i);
                    let sel = r.selected == Some((active, i));
                    let bg = if sel || noted {
                        t.ring.alpha(0.16)
                    } else if row.body.starts_with(' ') {
                        t.background
                    } else {
                        tint.alpha(0.10)
                    };
                    ui.row()
                        .w_fill()
                        .h(26)
                        .gap(6)
                        .items_center()
                        .bg(bg)
                        .children(|ui| {
                            let label = if row.n > 0 {
                                format!("+ {}", row.n)
                            } else {
                                "@@".into()
                            };
                            let mut add = false;
                            ui.row().w(112).children(|ui| {
                                add = ui
                                    .button("")
                                    .aria_label(&label)
                                    .w_fill()
                                    .small()
                                    .ghost()
                                    .disabled(row.n == 0)
                                    .tooltip(l.t("desk_note"))
                                    .clicked();
                                ui.row()
                                    .absolute()
                                    .inset(0)
                                    .gap(4)
                                    .items_center()
                                    .children(|ui| {
                                        ui.icon(if noted {
                                            I::MessageSquare
                                        } else if row.n == 0 {
                                            I::Code
                                        } else {
                                            I::Plus
                                        })
                                        .size(13)
                                        .text_color(
                                            if noted { t.ring } else { t.muted_foreground },
                                        );
                                        for n in [row.old, row.new] {
                                            ui.text(
                                                n.map_or_else(String::new, |n| format!("{n:>5}")),
                                            )
                                            .mono()
                                            .text_size(12)
                                            .w(43)
                                            .text_color(t.muted_foreground);
                                        }
                                    });
                            });
                            if add {
                                r.selected = Some((active, i));
                            }
                            ui.text(&row.body)
                                .mono()
                                .w_fill()
                                .text_size(13)
                                .text_color(if row.n == 0 { tint } else { t.foreground })
                                .truncate()
                                .tooltip(&row.body)
                                .selectable();
                        });
                });
        } else {
            if !busy && r.files.is_empty() && self.studio.note.is_empty() {
                parts::empty(ui, I::Check, l.t("desk_no_changes"));
            }
            ui.text(l.t("desk_diff_hint"))
                .muted()
                .text_size(12)
                .w_fill();
            let mut dirs = BTreeMap::<&str, Vec<(usize, &Diff, &str)>>::new();
            for (idx, f) in r.files.iter().enumerate() {
                let (dir, name) = f.path.rsplit_once(['/', '\\']).unwrap_or(("", &f.path));
                dirs.entry(dir).or_default().push((idx, f, name));
            }
            for (dir, files) in dirs {
                let folded = r.folded.contains(dir);
                if !dir.is_empty()
                    && view::list_row(ui, dir, false, |ui| {
                        ui.icon(if folded {
                            I::ChevronRight
                        } else {
                            I::ChevronDown
                        })
                        .size(14)
                        .text_color(t.muted_foreground);
                        ui.icon(I::Folder).size(16).text_color(t.ring);
                        ui.text(dir).font_medium().w_fill().truncate();
                        ui.text(files.len().to_string()).muted().text_size(12);
                    })
                    && !r.folded.remove(dir)
                {
                    r.folded.insert(dir.to_string());
                }
                if folded {
                    continue;
                }
                ui.column()
                    .w_fill()
                    .pl(if dir.is_empty() { 0 } else { 20 })
                    .gap(2)
                    .children(|ui| {
                        for (idx, f, name) in files {
                            if view::list_row(ui, &f.path, false, |ui| {
                                ui.icon(I::File).size(15).text_color(t.muted_foreground);
                                ui.text(name).text_size(13).w_fill().truncate();
                                ui.text(format!("+{}", f.added))
                                    .text_size(13)
                                    .text_color(parts::good(t));
                                ui.text(format!("−{}", f.removed))
                                    .text_size(13)
                                    .text_color(t.danger);
                            }) {
                                r.active = Some(idx);
                            }
                        }
                    });
            }
        }
        if send {
            let body = r.prompt(l);
            r.notes.clear();
            self.append_draft(&body);
            ui.close_dialog(ID);
        } else if refresh {
            self.review_changes();
        }
    }
}

#[test]
fn line_comments_keep_old_and_new_numbers() {
    let mut r = Review {
        files: parse(
            "diff --git a/lib.rs b/lib.rs\n--- a/lib.rs\n+++ b/lib.rs\n@@ -3,2 +5,2 @@\n c\n-old\n+new\n",
        ),
        text: "handle errors".into(),
        ..Default::default()
    };
    assert_eq!((r.files[0].added, r.files[0].removed), (1, 1));
    let rows = &r.files[0].lines;
    assert_eq!((rows[1].old, rows[1].new), (Some(3), Some(5)));
    assert_eq!((rows[2].old, rows[2].new), (Some(4), None));
    assert_eq!((rows[3].old, rows[3].new), (None, Some(6)));
    r.notes.push(r.note(0, 2).unwrap());
    r.notes.push(r.note(0, 3).unwrap());
    let prompt = r.prompt(Lang::En);
    assert!(prompt.contains("lib.rs:4\n-old"));
    assert!(prompt.contains("lib.rs:6\n+new"));
    assert!(prompt.contains("handle errors"));
}

#[test]
fn open_file_comment_and_stage_for_feedback() {
    use crate::tests::{click_control, click_named, preview};
    let dir = tempfile::tempdir().unwrap();
    let mut a = super::tests::sample(dir.path());
    git(&a.data.cwd, &["init", "-q"]).unwrap();
    fs::write(
        a.data.cwd.join("sample.rs"),
        "fn greet() {\n    println!(\"hi\");\n}\n",
    )
    .unwrap();
    let mut theme = crate::theme(false);
    theme.motion = 0.;
    let mut ctx = cpui::Context::new(theme);
    let mut canvas = cpui::Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut a);
    }
    click_control(&mut ctx, &mut canvas, &mut a, "desk_title");
    click_control(&mut ctx, &mut canvas, &mut a, "desk_review");
    assert_eq!(a.studio.page, Page::Review);
    // Git process startup on slower runners can outlast a fixed frame budget.
    let deadline = Instant::now() + Duration::from_secs(45);
    while a.studio.working() {
        assert!(
            Instant::now() < deadline,
            "Git review did not finish within 45s"
        );
        thread::sleep(Duration::from_millis(12));
        a.poll_desk_worker();
    }
    ctx.frame(&mut canvas, &mut a);
    assert_eq!(a.studio.reviews.files.len(), 1, "{}", a.studio.note);
    click_named(&mut ctx, &mut canvas, &mut a, "sample.rs");
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut a);
    }
    click_named(&mut ctx, &mut canvas, &mut a, "+ 2");
    assert_eq!(a.studio.reviews.selected, Some((0, 1)));
    a.studio.reviews.text = "extract the text".into();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut a);
    }
    preview(&canvas, "studio-diff");
    click_control(&mut ctx, &mut canvas, &mut a, "desk_save_note");
    assert_eq!(a.studio.reviews.notes.len(), 1);
    let button = format!("{} (1)", a.data.lang.t("desk_feedback"));
    click_named(&mut ctx, &mut canvas, &mut a, &button);
    assert!(a.draft.contains("sample.rs:2") && a.draft.contains("extract the text"));
    assert!(a.current_run().is_none());
}
