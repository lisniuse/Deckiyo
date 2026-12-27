//! Two read-only CodeWhale reports, displayed without exposing an argument editor.
use super::*;

pub(super) struct Report {
    title: &'static str,
    body: Body,
}
enum Body {
    Waiting(Receiver<Body>),
    Diagnosis { passed: bool, issues: Vec<String> },
    Receipt(V),
    Failed,
}

fn diagnosis(success: bool, text: &str) -> Body {
    let mut issues = Vec::new();
    for line in text.lines().map(str::trim) {
        let Some(detail) = line
            .strip_prefix("warning: ")
            .or_else(|| line.strip_prefix("error: "))
        else {
            continue;
        };
        if detail.starts_with("doctor:") && !issues.is_empty() {
            continue;
        }
        let detail = crate::activity::pretty(V::String(detail.replace('`', "")));
        if !issues.contains(&detail) {
            issues.push(detail);
        }
    }
    if issues.is_empty() && (!success || !text.contains("doctor: credentials and endpoints clean"))
    {
        return Body::Failed;
    }
    Body::Diagnosis {
        passed: success,
        issues,
    }
}

fn doctor(exe: &Path, cwd: &Path) -> Body {
    let Ok(out) = engine::codewhale_command(exe)
        .current_dir(cwd)
        .args(["config", "doctor"])
        .stdin(Stdio::null())
        .output()
    else {
        return Body::Failed;
    };
    diagnosis(
        out.status.success(),
        &format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}
fn receipt(exe: &Path, cwd: &Path, id: &str) -> Body {
    if id.is_empty()
        || id.starts_with('-')
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Body::Failed;
    }
    match json(exe, cwd, &["receipts", id, "--format", "json"]) {
        Ok(v) if v["totals"].is_object() && v["actions"].is_array() => Body::Receipt(v),
        _ => Body::Failed,
    }
}
impl Hub {
    fn request_report(
        &mut self,
        ui: &mut Ui<'_>,
        title: &'static str,
        read: impl FnOnce() -> Body + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        let wake = ui.waker();
        thread::spawn(move || {
            let _ = tx.send(read());
            wake.wake();
        });
        self.report = Some(Report {
            title,
            body: Body::Waiting(rx),
        });
        ui.open_dialog("engine-report");
    }
    pub(super) fn diagnose(&mut self, ui: &mut Ui<'_>, s: &state::Store) {
        let (exe, cwd) = (s.exe.clone(), s.cwd.clone());
        self.request_report(ui, "diagnose", move || doctor(&exe, &cwd));
    }
    pub fn receipt(&mut self, ui: &mut Ui<'_>, s: &state::Store, id: &str) {
        let (exe, cwd, id) = (s.exe.clone(), s.cwd.clone(), id.to_owned());
        self.request_report(ui, "session_receipts", move || receipt(&exe, &cwd, &id));
    }
    pub(super) fn report_dialog(&mut self, ui: &mut Ui<'_>, l: Lang) {
        let Some(report) = &mut self.report else {
            return;
        };
        if let Body::Waiting(rx) = &report.body {
            match rx.try_recv() {
                Ok(body) => report.body = body,
                Err(mpsc::TryRecvError::Disconnected) => report.body = Body::Failed,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let height = (ui.window_size().1 - 200.).min(380.);
        ui.dialog("engine-report")
            .title(l.t(report.title))
            .children(|ui| {
                let t = ui.theme();
                match &report.body {
                    Body::Waiting(_) => {
                        ui.row().gap(10).children(|ui| {
                            ui.spinner().size(16);
                            ui.text(l.t("loading")).muted();
                        });
                    }
                    Body::Failed => {
                        ui.text(l.t("report_failed")).w_fill().text_color(t.danger);
                    }
                    Body::Diagnosis { passed, issues } => {
                        let clean = *passed && issues.is_empty();
                        let color = if clean {
                            t.success
                        } else if *passed {
                            t.warning
                        } else {
                            t.danger
                        };
                        ui.row()
                            .w_fill()
                            .gap(10)
                            .p(12)
                            .rounded(8)
                            .bg(color.alpha(0.09))
                            .children(|ui| {
                                ui.icon(if clean { I::ShieldCheck } else { I::Info })
                                    .text_color(color)
                                    .size(19);
                                ui.text(l.t(if clean {
                                    "doctor_ok"
                                } else if *passed {
                                    "doctor_warning"
                                } else {
                                    "doctor_error"
                                }))
                                .font_medium()
                                .w_fill();
                            });
                        if !issues.is_empty() {
                            ui.scroll()
                                .w_fill()
                                .h(height.min(issues.len() as f32 * 74.))
                                .gap(8)
                                .children(|ui| {
                                    for issue in issues {
                                        ui.text(issue).w_fill().line_height(21).selectable();
                                    }
                                });
                        }
                    }
                    Body::Receipt(value) => draw_receipt(ui, l, value, height),
                }
                ui.row().w_fill().justify_end().children(|ui| {
                    if ui.button(l.t("close")).primary().clicked() {
                        ui.close_dialog("engine-report");
                    }
                });
            });
        if !ui.is_dialog_open("engine-report") {
            self.report = None;
        }
    }
}
fn draw_receipt(ui: &mut Ui<'_>, l: Lang, v: &V, height: f32) {
    let t = ui.theme();
    let totals = &v["totals"];
    ui.row().w_fill().gap(8).children(|ui| {
        for (key, count) in [
            ("report_files", &totals["files_changed"]),
            ("report_approvals", &totals["approvals"]["total"]),
            ("report_failures", &totals["failures"]),
            ("tokens", &v["usage"]["tokens"]["total"]),
        ] {
            ui.column()
                .w_fill()
                .p(10)
                .gap(4)
                .bg(crate::chrome::panel_fill(t))
                .rounded(8)
                .children(|ui| {
                    ui.text(l.t(key)).muted().text_size(12);
                    ui.text(
                        count
                            .as_u64()
                            .map_or_else(|| "—".to_string(), |n| n.to_string()),
                    )
                    .font_semibold()
                    .text_size(17);
                });
        }
    });
    let actions = array(&v["actions"]);
    if actions.is_empty() {
        ui.text(l.t("report_empty")).w_fill().muted();
    } else {
        ui.scroll()
            .w_fill()
            .h((height - 100.).min(80. * actions.len() as f32))
            .gap(8)
            .children(|ui| {
                for action in actions {
                    let (key, color) = match val(action, "status") {
                        "ok" | "success" | "completed" => ("call_done", t.success),
                        "failed" | "error" => ("call_error", t.danger),
                        "blocked" | "denied" => ("tool_not_allowed", t.warning),
                        _ => ("call_logged", t.muted_foreground),
                    };
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.row().size(7, 7).rounded(4).bg(color);
                        let label = match val(action, "kind") {
                            "workspace_change" => l.t("report_changes"),
                            _ if !val(action, "tool").is_empty() => val(action, "tool"),
                            _ => val(action, "kind"),
                        };
                        ui.text(label).font_medium().w_fill().truncate();
                        ui.text(l.t(key)).text_color(color).text_size(12);
                    });
                    for file in array(&action["files"]) {
                        ui.row().pl(15).w_fill().gap(8).children(|ui| {
                            ui.text(val(file, "path"))
                                .text_size(13)
                                .w_fill()
                                .selectable();
                            if let Some(n) = file["lines_added"].as_u64() {
                                ui.text(format!("+{n}")).text_color(t.success);
                            }
                            if let Some(n) = file["lines_removed"].as_u64() {
                                ui.text(format!("−{n}")).text_color(t.danger);
                            }
                        });
                    }
                    line(ui);
                }
            });
    }
    if v["omitted_actions"].as_u64().unwrap_or(0) > 0 {
        ui.text(l.t("report_partial"))
            .w_fill()
            .muted()
            .text_size(12);
    }
    ui.text(l.t("report_local")).muted().text_size(12).w_fill();
}

#[cfg(test)]
pub(crate) fn test_reports(s: &state::Store) {
    assert!(matches!(doctor(&s.exe, &s.cwd), Body::Diagnosis { .. }));
    let sessions = crate::history::scan(&s.cwd.join("state/sessions"));
    if let Some(id) = sessions.first().and_then(|s| s.session.as_deref()) {
        assert!(matches!(receipt(&s.exe, &s.cwd, id), Body::Receipt(_)));
    }
}

#[test]
fn doctor_separates_warnings_from_success() {
    assert!(
        matches!(diagnosis(true,"doctor: credentials and endpoints clean"),Body::Diagnosis{passed:true,issues} if issues.is_empty())
    );
    assert!(
        matches!(diagnosis(true,"warning: ignored setting\ndoctor: credentials and endpoints clean"),Body::Diagnosis{passed:true,issues} if issues.len()==1)
    );
    assert!(
        matches!(diagnosis(false,"error: invalid URL\nerror: doctor: 1 error(s): invalid URL"),Body::Diagnosis{passed:false,issues} if issues==["invalid URL"])
    );
    assert!(matches!(diagnosis(false, "Usage: ignored"), Body::Failed));
}

#[test]
fn report_windows() {
    use cpui::{App, Context, Offscreen};
    struct Preview(Hub, Lang);
    impl App for Preview {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.open_dialog("engine-report");
            self.0.report_dialog(ui, self.1);
        }
    }
    for (name, title, body) in [
        (
            "doctor",
            "diagnose",
            diagnosis(true, "doctor: credentials and endpoints clean"),
        ),
        (
            "receipt",
            "session_receipts",
            Body::Receipt(serde_json::json!({
                "totals":{"files_changed":2,"approvals":{"total":1},"failures":0},
                "usage":{"tokens":{"total":1234}},
                "actions":[{"kind":"workspace_change","status":"ok","files":[{"path":"src/main.rs","lines_added":12,"lines_removed":4},{"path":"Cargo.toml","lines_added":0,"lines_removed":2}]},{"kind":"tool","tool":"read","status":"ok"}]
            })),
        ),
    ] {
        let mut demo = Preview(
            Hub {
                report: Some(Report { title, body }),
                ..Default::default()
            },
            Lang::Zh,
        );
        let mut t = crate::theme(false);
        t.motion = 0.;
        let mut ctx = Context::new(t);
        let mut canvas = Offscreen::new(760., 550., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut demo);
        }
        let target = if name == "doctor" {
            Lang::Zh.t("doctor_ok")
        } else {
            "src/main.rs"
        };
        assert!(
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, node)| node.value() == Some(target) || node.label() == Some(target))
        );
        crate::tests::preview(&canvas, name);
    }
}
