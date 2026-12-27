//! A shared timeline for the CodeWhale runtime and Deckiyo's local scheduler.
//! Sort by the actual start time so a catch-up run appears when it executed.
use super::*;
use chrono::{DateTime, Local};
use std::cmp::Reverse;

// A local occurrence lives on its original conversation turn. The task
// stores only the opaque group key, never a copy of the prompt or answer.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub(crate) struct Occurrence {
    pub group: String,
    pub started: i64,
    pub source: Source,
}
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Source {
    Scheduled,
    Manual,
    CatchUp(i64),
}
pub(crate) struct Row<T> {
    pub key: String,
    pub at: Option<i64>,
    pub status: &'static str,
    pub source: Option<&'static str>,
    pub data: T,
}

pub(super) fn timestamp(row: &V) -> Option<i64> {
    ["started_at", "created_at", "scheduled_for", "ended_at"]
        .iter()
        .find_map(|key| {
            DateTime::parse_from_rfc3339(val(row, key))
                .ok()
                .map(|v| v.timestamp_millis())
        })
}
fn local(ms: Option<i64>) -> Option<DateTime<Local>> {
    DateTime::from_timestamp_millis(ms?).map(|v| v.with_timezone(&Local))
}
pub(crate) fn label(l: Lang, ms: Option<i64>) -> String {
    local(ms)
        .map(|d| {
            d.format(if l == Lang::Zh {
                "%Y年%m月%d日 %H:%M:%S"
            } else {
                "%b %d, %Y · %H:%M:%S"
            })
            .to_string()
        })
        .unwrap_or_else(|| l.t("runs_no_time").into())
}
pub(super) fn status(run: &V) -> &'static str {
    match val(run, "status") {
        "completed" => "task_completed",
        "failed" => "task_failed",
        "running" | "in_progress" => "task_running",
        "queued" | "pending" => "task_queued",
        "interrupted" => "runs_interrupted",
        "canceled" | "cancelled" => "cancelled",
        _ => "desk_unknown",
    }
}

fn row<T>(
    ui: &mut Ui<'_>,
    l: Lang,
    entry: &Row<T>,
    latest: bool,
    body: &mut impl FnMut(&mut Ui<'_>, &T),
) {
    let t = ui.theme();
    let (kind, tint) = match entry.status {
        "task_completed" => (I::Check, crate::studio::parts::good(t)),
        "task_failed" | "runs_interrupted" => (I::Error, t.danger),
        "task_waiting" => (I::Lock, t.warning),
        "task_running" | "task_queued" => (I::Clock, t.ring),
        _ => (I::Info, t.muted_foreground),
    };
    let mut expanded = ui.local_mut(("run-open", &entry.key, latest), || latest, |s| *s);
    let stamp = label(l, entry.at);
    let label = format!("{stamp} · {}", l.t(entry.status));
    let time = if latest {
        stamp
    } else {
        local(entry.at)
            .map(|d| d.format("%H:%M:%S").to_string())
            .unwrap_or(stamp)
    };
    ui.column()
        .w_fill()
        .p(9)
        .gap(8)
        .rounded(10)
        .border(1, t.border)
        .bg(crate::chrome::panel_fill(t))
        .children(|ui| {
            let pressed = ui.row().w_fill().children(|ui| {
                let clicked = ui
                    .button("")
                    .aria_label(&label)
                    .w_fill()
                    .ghost()
                    .tooltip(&label)
                    .clicked();
                ui.row()
                    .absolute()
                    .inset(0)
                    .px(8)
                    .gap(7)
                    .items_center()
                    .children(|ui| {
                        ui.icon(if expanded {
                            I::ChevronDown
                        } else {
                            I::ChevronRight
                        })
                        .size(14)
                        .text_color(t.muted_foreground);
                        ui.text(&time)
                            .font_medium()
                            .text_size(13)
                            .w_fill()
                            .truncate();
                        if let Some(key) = entry.source
                            && ui.window_size().0 > 830.
                        {
                            ui.text(l.t(key)).text_size(12).muted();
                        }
                        if entry.status == "task_running" {
                            ui.spinner().size(13);
                        } else {
                            ui.icon(kind).size(14).text_color(tint);
                        }
                        ui.text(l.t(entry.status)).text_size(12).text_color(tint);
                    });
                clicked
            });
            if pressed {
                expanded = !expanded;
                ui.request_repaint();
            }
            if expanded {
                line(ui);
                ui.column().w_fill().px(7).pb(6).gap(9).children(|ui| {
                    if let Some(key) = entry.source
                        && ui.window_size().0 <= 830.
                    {
                        ui.text(l.t(key)).muted().text_size(12);
                    }
                    body(ui, &entry.data)
                });
            }
        });
    ui.local_mut(
        ("run-open", &entry.key, latest),
        || latest,
        |s| *s = expanded,
    );
}

pub(crate) fn timeline<T>(
    ui: &mut Ui<'_>,
    l: Lang,
    mut entries: Vec<Row<T>>,
    mut body: impl FnMut(&mut Ui<'_>, &T),
) {
    entries.sort_by_key(|r| Reverse(r.at));
    let Some((latest, others)) = entries.split_first() else {
        crate::studio::parts::empty(ui, I::History, l.t("task_none"));
        return;
    };
    ui.text(l.t("runs_latest")).font_semibold().text_size(14);
    ui.key((&latest.key, "latest"), |ui| {
        row(ui, l, latest, true, &mut body)
    });
    if others.is_empty() {
        return;
    }
    let mut open = ui.local_mut("earlier-runs", || false, |s| *s);
    let caption = l
        .t("runs_earlier")
        .replace("{n}", &others.len().to_string());
    if ui
        .button(caption)
        .icon(if open {
            I::ChevronDown
        } else {
            I::ChevronRight
        })
        .ghost()
        .small()
        .clicked()
    {
        open = !open;
        ui.local_mut("earlier-runs", || open, |s| *s = open);
        ui.request_repaint();
    }
    if !open {
        return;
    }
    let day = |r: &Row<T>| local(r.at).map(|dt| dt.date_naive());
    let limit = ui.local_mut("run-limit", || 24usize, |count| *count);
    let shown = &others[..limit.min(others.len())];
    for group in shown.chunk_by(|a, b| day(a) == day(b)) {
        let name = day(&group[0])
            .map(|d| {
                d.format(if l == Lang::Zh {
                    "%Y年%m月%d日"
                } else {
                    "%b %d, %Y"
                })
                .to_string()
            })
            .unwrap_or_else(|| l.t("runs_no_time").into());
        ui.text(format!("{}  ·  {}", name, group.len()))
            .muted()
            .font_medium()
            .text_size(12);
        for e in group {
            ui.key((&e.key, "older"), |ui| row(ui, l, e, false, &mut body));
        }
    }
    if shown.len() < others.len()
        && ui
            .button(
                l.t("runs_more")
                    .replace("{n}", &(others.len() - shown.len()).to_string()),
            )
            .outline()
            .small()
            .clicked()
    {
        ui.local_mut("run-limit", || limit, |count| *count += 24);
        ui.request_repaint();
    }
}

pub(super) fn native(
    ui: &mut Ui<'_>,
    l: Lang,
    data: &V,
    open: &mut Option<delivery::Target>,
    inbox: &approvals::Inbox,
    retry: &mut bool,
    api: Option<&Api>,
) {
    let active = rows(data).iter().any(approvals::active);
    let entries = rows(data)
        .iter()
        .enumerate()
        .map(|(idx, run)| {
            let since = inbox.for_turn(run);
            Row {
                key: run["id"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| idx.to_string()),
                at: timestamp(run),
                status: if since.is_some() {
                    "task_waiting"
                } else {
                    status(run)
                },
                source: None,
                data: (run, since),
            }
        })
        .collect();
    let task = rows(data).first().map(|r| val(r, "automation_id"));
    ui.key(("codewhale-runs", task), |ui| {
        timeline(ui, l, entries, |ui, &(run, since)| {
            approvals::timing(ui, run, since, l);
            if matches!(
                val(run, "status"),
                "failed" | "cancelled" | "canceled" | "interrupted"
            ) && ui
                .button(l.t("task_retry"))
                .small()
                .outline()
                .icon(I::Play)
                .disabled(active)
                .clicked()
            {
                *retry = true;
            }
            if let Some(target) = delivery::Target::from_run(run) {
                if ui
                    .button(l.t("task_follow"))
                    .icon(I::MessageCircle)
                    .small()
                    .clicked()
                {
                    *open = Some(target.clone());
                }
                if run["_deferred"] == true
                    && let Some(api) = api
                {
                    deferred(ui, l, api, &target);
                    return;
                }
                let text = val(run, "_answer");
                if !text.is_empty() {
                    markdown_view::draw(ui, text, l);
                } else {
                    ui.text(l.t("task_result_missing"))
                        .text_size(12)
                        .muted()
                        .w_fill();
                }
            } else if let Some(id) = run["task_id"].as_str() {
                ui.text(id).muted().text_size(12).selectable();
            }
        })
    });
}

fn deferred(ui: &mut Ui<'_>, l: Lang, api: &Api, target: &delivery::Target) {
    use std::sync::Arc;
    enum Reply {
        Waiting(Receiver<Option<String>>),
        Done(Option<Arc<String>>),
    }
    let wake = ui.waker();
    let start = || {
        let (tx, rx) = mpsc::channel();
        let (api, target, wake) = (api.clone(), target.clone(), wake.clone());
        thread::spawn(move || {
            let _ = tx.send(delivery::earlier_answer(&api, &target, l));
            wake.wake();
        });
        Reply::Waiting(rx)
    };
    let key = ("prior-run", &target.thread, &target.run, &api.profile);
    let answer = ui.local_mut(key, start, |value| {
        if let Reply::Waiting(rx) = value {
            match rx.try_recv() {
                Ok(reply) => *value = Reply::Done(reply.filter(|s| !s.is_empty()).map(Arc::new)),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(_) => *value = Reply::Done(None),
            }
        }
        match value {
            Reply::Waiting(_) => None,
            Reply::Done(answer) => Some(answer.clone()),
        }
    });
    match answer {
        Some(Some(text)) => markdown_view::draw(ui, &text, l),
        Some(None) => {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                ui.text(l.t("task_result_missing"))
                    .w_fill()
                    .muted()
                    .text_size(12);
                if icon(ui, I::Refresh, l.t("refresh")) {
                    ui.local_mut(key, start, |value| *value = start());
                }
            });
        }
        None => {
            ui.spinner().size(14);
        }
    }
}
