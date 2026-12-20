//! User-wide instructions, separate from project files and PilotDeck preferences.
mod storage;
use super::*;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use storage::{Agents, Files, Result};

const BASE: &str = include_str!("../../assets/codewhale-0.10.5.md");

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) enum Tab {
    #[default]
    Agents,
    Files,
    Base,
}
impl Tab {
    fn label(self) -> &'static str {
        match self {
            Self::Agents => "instructions_agents",
            Self::Files => "instructions_files",
            Self::Base => "instructions_base",
        }
    }
}
pub(super) fn search(q: &str) -> Option<Tab> {
    if matches(
        q,
        &[
            "global_instructions",
            "instructions_agents",
            "instructions_about",
        ],
    ) {
        Some(Tab::Agents)
    } else if matches(q, &["instructions_files", "instructions_add"]) || "instructions".contains(q)
    {
        Some(Tab::Files)
    } else if matches(q, &["instructions_base"])
        || "system prompt".contains(q)
        || "系统提示词".contains(q)
    {
        Some(Tab::Base)
    } else {
        None
    }
}

#[derive(Default)]
pub(super) struct Form {
    pub tab: Tab,
    agents: Option<Result<Agents>>,
    files: Option<Result<Files>>,
    exe: PathBuf,
    loading: Option<Receiver<Result<Files>>>,
    agents_error: Option<&'static str>,
    files_error: Option<&'static str>,
    confirm: bool,
}
impl Form {
    fn changed(&self, tab: Tab) -> bool {
        match tab {
            Tab::Agents => self
                .agents
                .as_ref()
                .is_some_and(|s| s.as_ref().is_ok_and(|a| a.dirty())),
            Tab::Files => self
                .files
                .as_ref()
                .is_some_and(|s| s.as_ref().is_ok_and(|a| a.dirty())),
            Tab::Base => false,
        }
    }
    pub fn dirty(&self) -> bool {
        self.changed(Tab::Agents) || self.changed(Tab::Files)
    }

    fn reload(&mut self) {
        match self.tab {
            Tab::Agents => {
                self.agents = None;
                self.agents_error = None;
            }
            Tab::Files => {
                self.files = None;
                self.files_error = None;
                self.loading = None;
            }
            Tab::Base => {}
        }
        self.confirm = false;
    }

    fn load_files(&mut self, ui: &mut Ui<'_>, exe: &PathBuf) {
        if self.exe != *exe && !self.changed(Tab::Files) {
            self.reload();
        }
        if self.loading.is_none() && self.files.is_none() {
            self.exe = exe.clone();
            let path = exe.clone();
            let (tx, rx) = mpsc::channel();
            self.loading = Some(rx);
            let wake = ui.waker();
            std::thread::spawn(move || {
                let result = routes::config_path(&path)
                    .ok_or("instructions_unavailable")
                    .and_then(Files::load);
                let _ = tx.send(result);
                wake.wake();
            });
        }
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    self.loading = None;
                    self.files = Some(result.unwrap_or(Err("instructions_unavailable")));
                }
            }
        }
    }
    fn tabs(&mut self, ui: &mut Ui<'_>, l: Lang) {
        let t = ui.theme();
        ui.row()
            .w_fill()
            .p(3)
            .gap(3)
            .rounded(9)
            .bg(tint(t, 0.05, 0.055))
            .children(|ui| {
                for tab in [Tab::Agents, Tab::Files, Tab::Base] {
                    let mut theme = t;
                    theme.foreground = if self.tab == tab {
                        t.foreground
                    } else {
                        t.muted_foreground
                    };
                    theme.background = t.background;
                    let title = if self.changed(tab) {
                        format!("{}  •", l.t(tab.label()))
                    } else {
                        l.t(tab.label()).into()
                    };
                    let clicked = ui.with_theme(theme, |ui| {
                        let b = ui.button(title).w_fill().aria_label(l.t(tab.label()));
                        if self.tab == tab {
                            b.outline().clicked()
                        } else {
                            b.ghost().clicked()
                        }
                    });
                    if clicked {
                        self.tab = tab;
                        self.confirm = false;
                        ui.request_repaint();
                    }
                }
            });
    }
}

fn source_line(ui: &mut Ui<'_>, path: &std::path::Path) {
    let t = ui.theme();
    let (_, r) = ui
        .row()
        .w_fill()
        .gap(7)
        .items_center()
        .children_with_response(|ui| {
            ui.icon(I::FileText).size(15).text_color(t.muted_foreground);
            ui.text(path.display())
                .text_size(12)
                .muted()
                .truncate()
                .w_fill()
                .selectable();
        });
    ui.tooltip(&r, path.display());
}

fn file_list(ui: &mut Ui<'_>, files: &mut Files, l: Lang, error: &mut Option<&'static str>) {
    let t = ui.theme();
    source_line(ui, &files.path);
    ui.text(l.t("instructions_files_about"))
        .muted()
        .text_size(13)
        .w_fill();
    if let Some(paths) = ui.file_dialog_result("instruction-files") {
        *error = files.add(paths).err();
    }
    let mut change = None;
    ui.scroll().fill().gap(5).children(|ui| {
        if files.paths.is_empty() {
            ui.column()
                .w_fill()
                .items_center()
                .py(38)
                .gap(8)
                .children(|ui| {
                    ui.icon(I::Files).size(26).text_color(t.muted_foreground);
                    ui.text(l.t("instructions_no_files")).muted();
                });
        }
        for (i, path) in files.paths.iter().enumerate() {
            let (_, row) = ui
                .row()
                .w_fill()
                .items_center()
                .gap(7)
                .px(10)
                .py(8)
                .rounded(8)
                .bg(tint(t, 0.03, 0.04))
                .children_with_response(|ui| {
                    ui.text((i + 1).to_string()).text_size(12).muted();
                    ui.column().w_fill().gap(3).children(|ui| {
                        ui.text(path.rsplit(['/', '\\']).next().unwrap_or(path))
                            .font_medium()
                            .w_fill()
                            .truncate();
                        ui.text(path).muted().text_size(12).truncate().w_fill();
                    });
                    for (icon, label, blocked, to) in [
                        (
                            I::ArrowUp,
                            "instructions_up",
                            i == 0,
                            Some(i.saturating_sub(1)),
                        ),
                        (
                            I::ArrowDown,
                            "instructions_down",
                            i + 1 == files.paths.len(),
                            Some(i + 1),
                        ),
                        (I::Close, "instructions_remove", false, None),
                    ] {
                        if ui
                            .button(l.t(label))
                            .icon(icon)
                            .icon_only()
                            .ghost()
                            .small()
                            .disabled(blocked)
                            .tooltip(l.t(label))
                            .clicked()
                        {
                            change = Some((i, to));
                        }
                    }
                });
            ui.tooltip(&row, path);
        }
    });
    if let Some((i, to)) = change {
        if let Some(to) = to {
            files.paths.swap(i, to);
        } else {
            files.paths.remove(i);
        }
        *error = None;
        ui.request_repaint();
    }
    if ui
        .button(l.t("instructions_add"))
        .outline()
        .icon(I::Plus)
        .clicked()
    {
        ui.show_file_dialog(
            "instruction-files",
            FileDialog::open_files().title(l.t("instructions_add")),
        );
    }
}

fn reference(ui: &mut Ui<'_>, l: Lang, version: &str) {
    let t = ui.theme();
    ui.row().w_fill().items_center().gap(8).children(|ui| {
        ui.text("CodeWhale 0.10.5").font_semibold();
        ui.text(l.t("instructions_readonly")).muted().text_size(12);
        ui.spacer();
        if icon(ui, I::Copy, l.t("copy")) {
            ui.copy_text(BASE);
            ui.toast(l.t("copied"));
        }
    });
    ui.text(l.t("instructions_builtin_note"))
        .text_size(13)
        .muted()
        .w_fill();
    if !version.is_empty() && version != "0.10.5" {
        ui.text(l.t("instructions_version"))
            .text_size(12)
            .text_color(t.warning)
            .w_fill();
    }
    line(ui);
    ui.scroll()
        .fill()
        .pr(10)
        .children(|ui| crate::markdown_view::draw(ui, BASE, l));
}

impl Deck {
    pub(super) fn instruction_preferences(&mut self, ui: &mut Ui<'_>, l: Lang) {
        let busy = self.any_running();
        let form = &mut self.prefs.instructions;
        let t = ui.theme();
        let mut saved = false;
        ui.column().fill().px(20).pb(16).gap(12).children(|ui| {
            form.tabs(ui, l);
            ui.key(form.tab, |ui| {
                let mut error = None;
                let mut editable = false;
                match form.tab {
                    Tab::Base => {
                        reference(ui, l, &self.version);
                        return;
                    }
                    Tab::Agents => {
                        match form
                            .agents
                            .get_or_insert_with(|| storage::agents_path().and_then(Agents::load))
                        {
                            Ok(doc) => {
                                editable = true;
                                source_line(ui, &doc.path);
                                ui.text(l.t("instructions_about"))
                                    .text_size(13)
                                    .muted()
                                    .w_fill();
                                ui.textarea(&mut doc.text)
                                    .multiline(8)
                                    .h_fill()
                                    .w_fill()
                                    .placeholder(l.t("instructions_empty"))
                                    .aria_label(l.t("instructions_agents"));
                                ui.row().w_fill().items_center().children(|ui| {
                                    if doc.text.len() > 100 * 1024 {
                                        ui.text(l.t("instructions_large"))
                                            .text_color(t.warning)
                                            .text_size(12)
                                            .w_fill();
                                    } else if doc.missing() {
                                        ui.text(l.t("instructions_new")).text_size(12).muted();
                                    }
                                    ui.spacer();
                                    ui.text(format!(
                                        "{} {}",
                                        doc.text.len(),
                                        l.t("instructions_bytes")
                                    ))
                                    .muted()
                                    .text_size(12);
                                });
                                error = form.agents_error;
                            }
                            Err(e) => {
                                error = Some(*e);
                                ui.spacer();
                            }
                        }
                    }
                    Tab::Files => {
                        form.load_files(ui, &self.data.exe);
                        match &mut form.files {
                            None => {
                                ui.row().gap(8).children(|ui| {
                                    ui.spinner().size(14);
                                    ui.text(l.t("loading")).muted();
                                });
                                ui.spacer();
                            }
                            Some(Err(e)) => {
                                error = Some(*e);
                                ui.spacer();
                            }
                            Some(Ok(list)) => {
                                file_list(ui, list, l, &mut form.files_error);
                                editable = form.exe == self.data.exe;
                                error = if editable {
                                    form.files_error
                                } else {
                                    Some("instructions_changed_exe")
                                };
                            }
                        }
                    }
                }
                let dirty = form.changed(form.tab);
                if let Some(key) = error {
                    ui.text(l.t(key))
                        .text_color(t.danger)
                        .text_size(12)
                        .w_fill()
                        .selectable();
                } else if busy {
                    ui.text(l.t("config_busy")).muted().text_size(12).w_fill();
                }
                line(ui);
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    if form.confirm {
                        ui.spacer();
                        if ui.button(l.t("cancel")).ghost().clicked() {
                            form.confirm = false;
                        }
                        if ui.button(l.t("instructions_reload")).danger().clicked() {
                            form.reload();
                        }
                        return;
                    }
                    if ui
                        .button(l.t(if dirty { "discard" } else { "refresh" }))
                        .ghost()
                        .icon(I::Refresh)
                        .clicked()
                    {
                        if dirty {
                            form.confirm = true;
                        } else {
                            form.reload();
                        }
                    }
                    ui.spacer();
                    if dirty {
                        ui.text(l.t("instructions_dirty")).muted().text_size(12);
                    }
                    if ui
                        .button(l.t("save"))
                        .primary()
                        .disabled(!editable || busy || !dirty)
                        .clicked()
                    {
                        let result = match form.tab {
                            Tab::Agents => form
                                .agents
                                .as_mut()
                                .and_then(|v| v.as_mut().ok())
                                .map(Agents::save),
                            Tab::Files => form
                                .files
                                .as_mut()
                                .and_then(|v| v.as_mut().ok())
                                .map(Files::save),
                            Tab::Base => None,
                        };
                        if let Some(result) = result {
                            saved = result.is_ok();
                            if form.tab == Tab::Agents {
                                form.agents_error = result.err();
                            } else {
                                form.files_error = result.err();
                            }
                            ui.request_repaint();
                        }
                    }
                });
            });
        });
        if saved {
            self.output_changed();
            ui.toast(l.t("instructions_saved"));
        }
    }
}

#[cfg(test)]
mod tests;
