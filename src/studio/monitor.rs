use super::*;
#[derive(Default)]
pub(super) struct Metrics {
    pub balance: Vec<String>,
    pub confirm: bool,
}
fn totals(a: &Deck, group: usize) -> BTreeMap<String, (u64, u64, usize, f64, usize)> {
    let mut all = BTreeMap::new();
    for c in &a.data.chats {
        for t in c.turns.iter().filter(|t| !t.trace.inherited) {
            let Some((input, output)) = t.usage else {
                continue;
            };
            let key = match group {
                1 => format!("{} · {}", c.agent.name(), t.model),
                2 => c.cwd.to_string_lossy().to_string(),
                3 => t
                    .completed_ms
                    .and_then(chrono::DateTime::from_timestamp_millis)
                    .map(|d| {
                        d.with_timezone(&chrono::Local)
                            .format("%Y-%m-%d")
                            .to_string()
                    })
                    .unwrap_or_else(|| "—".into()),
                _ => c.agent.name().into(),
            };
            let row = all.entry(key).or_insert((0u64, 0u64, 0usize, 0f64, 0usize));
            row.0 = row.0.saturating_add(input);
            row.1 = row.1.saturating_add(output);
            row.2 += 1;
            if let Some(cost) = t.trace.cost {
                row.3 += cost;
                row.4 += 1;
            }
        }
    }
    all
}
fn balance(l: Lang) -> Result<tools::Report, String> {
    let fail = || l.t("desk_balance_error").to_string();
    if std::env::var("DEEPSEEK_BASE_URL").is_ok_and(|v| {
        !matches!(
            v.trim_end_matches('/'),
            "https://api.deepseek.com" | "https://api.deepseek.com/v1"
        )
    }) {
        return Err(fail());
    }
    let key = std::env::var("DEEPSEEK_API_KEY")
        .ok()
        .filter(|k| !k.is_empty() && !k.contains(char::is_control))
        .ok_or_else(fail)?;
    let config = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(10)))
        .build();
    let raw = ureq::Agent::new_with_config(config)
        .get("https://api.deepseek.com/user/balance")
        .header("Authorization", format!("Bearer {key}"))
        .call()
        .map_err(|_| fail())?
        .body_mut()
        .with_config()
        .limit(65536)
        .read_to_string()
        .map_err(|_| fail())?;
    let v: V = serde_json::from_str(&raw).map_err(|_| fail())?;
    let rows = v["balance_infos"]
        .as_array()
        .ok_or_else(fail)?
        .iter()
        .filter_map(|row| {
            let cur = row["currency"]
                .as_str()
                .filter(|s| matches!(*s, "USD" | "CNY"))?;
            let n = row["total_balance"]
                .as_str()?
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())?;
            Some(format!("DeepSeek  ·  {cur} {n:.4}"))
        })
        .collect::<Vec<_>>();
    if rows.is_empty() {
        return Err(fail());
    }
    Ok(tools::Report::Balance(rows))
}
fn window(c: &Chat) -> (Option<u64>, Option<u64>, bool) {
    let Some(turn) = c.turns.last() else {
        return (None, None, true);
    };
    let limit = turn.trace.limit.or_else(|| {
        c.turns
            .iter()
            .rev()
            .take_while(|t| t.model == turn.model)
            .find_map(|t| t.trace.limit)
    });
    (turn.trace.used, limit, turn.trace.estimated)
}
impl Deck {
    pub(crate) fn context_ring(&mut self, ui: &mut Ui<'_>) {
        let Some(c) = self.current() else { return };
        let (used, limit, estimate) = window(c);
        let ratio = used
            .zip(limit.filter(|n| *n > 0))
            .map(|(a, b)| (a as f32 / b as f32).clamp(0., 1.));
        let l = self.data.lang;
        let hint = match ratio {
            Some(n) => format!(
                "{}  {}{:.0}%",
                l.t("desk_context"),
                if estimate { "≈" } else { "" },
                n * 100.
            ),
            _ => l.t("desk_context").to_string(),
        };
        let r = ui.canvas(26., 26.).aria_label(&hint).paint(|p| {
            let t = *p.theme();
            let pct = ratio.unwrap_or(0.);
            let tint = if pct >= 0.9 {
                t.danger
            } else if pct >= 0.75 {
                t.warning
            } else {
                t.accent
            };
            p.circle((13., 13.), 8., 2.3, t.border_strong);
            let point = |n: f32| {
                let a = n * std::f32::consts::TAU;
                (13. + 8. * a.sin(), 13. - 8. * a.cos())
            };
            for i in 0..(pct * 60.).round() as usize {
                p.line(
                    point(i as f32 / 60.),
                    point((i + 1) as f32 / 60.),
                    2.5,
                    tint,
                );
            }
            if ratio.is_none() {
                p.circle((13., 13.), 1., 2., t.muted_foreground);
            }
        });
        ui.tooltip(&r, hint);
        if crate::hit(ui, r) {
            self.open_desk(ui, Page::Context);
        }
    }
    pub(super) fn context_view(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        let caps = self.caps();
        let mut compact = false;
        let mut refresh = false;
        if let Some(c) = self.current() {
            let (usage, limit, estimated) = window(c);
            let num = |n: Option<u64>| n.map(|n| n.to_string()).unwrap_or_else(|| "—".into());
            let pct = usage
                .zip(limit.filter(|n| *n != 0))
                .map(|(a, b)| format!("  ·  {:.1}%", a as f64 / b as f64 * 100.))
                .unwrap_or_default();
            let t = ui.theme();
            let ratio = usage
                .zip(limit.filter(|n| *n > 0))
                .map(|(u, cap)| (u as f32 / cap as f32).clamp(0., 1.));
            ui.column()
                .rounded(12)
                .w_fill()
                .gap(10)
                .p(16)
                .border(1, t.border)
                .bg(crate::chrome::panel_fill(t))
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(9).children(|ui| {
                        ui.image(c.agent.icon(t.is_dark())).size(20, 20);
                        ui.text(c.agent.name()).font_semibold().text_size(16);
                        ui.text(state::short(self.model(), 35))
                            .muted()
                            .text_size(13)
                            .truncate()
                            .w_fill();
                    });
                    ui.text(format!(
                        "{}{} / {} {}",
                        if estimated && usage.is_some() {
                            "≈ "
                        } else {
                            ""
                        },
                        num(usage),
                        num(limit),
                        pct
                    ))
                    .font_semibold()
                    .text_size(21);
                    if let Some(f) = ratio {
                        let width = (ui.window_size().0 - 48.).min(1020.);
                        let size = width - if width < 750. { 140. } else { 272. };
                        let tint = if f >= 0.9 {
                            t.danger
                        } else if f >= 0.75 {
                            t.warning
                        } else {
                            t.accent
                        };
                        ui.row()
                            .w_fill()
                            .h(6)
                            .rounded(3)
                            .bg(t.border)
                            .children(|ui| {
                                ui.row().h(6).w(size * f).rounded(3).bg(tint);
                            });
                    }
                });
            if let Some(t) = c.turns.last()
                && !t.trace.plan.is_empty()
            {
                parts::card(ui, |ui| {
                    ui.row().gap(12).w_fill().items_center().children(|ui| {
                        let done = t.trace.plan.iter().filter(|step| step.1 == 2).count();
                        ui.text(l.t("desk_plan")).font_semibold().w_fill();
                        ui.text(format!("{done}/{}", t.trace.plan.len()))
                            .text_size(12)
                            .muted();
                    });
                    parts::plan(ui, &t.trace.plan);
                });
            }
            let mut history = vec![];
            for (i, turn) in c.turns.iter().enumerate().rev() {
                let trace = &turn.trace;
                if trace.compactions.is_empty() {
                    if trace.previous.is_some() {
                        history.push((i, trace.previous, trace.used));
                    }
                } else {
                    history.extend(trace.compactions.iter().rev().map(|&(a, b)| (i, a, b)));
                }
            }
            if !history.is_empty() {
                parts::card(ui, |ui| {
                    parts::heading(ui, l.t("desk_compactions"), history.len());
                    for (i, a, b) in history {
                        ui.row().w_fill().gap(10).children(|ui| {
                            ui.icon(I::Shrink).size(15).text_color(t.muted_foreground);
                            ui.text(l.t("desk_round").replace("{n}", &(i + 1).to_string()))
                                .w_fill()
                                .muted()
                                .text_size(13);
                            ui.text(format!("{}  →  {}", num(a), num(b))).text_size(13);
                        });
                    }
                });
            }
            let busy = c.live.run.is_some()
                || self.studio.working()
                || c.session.is_none()
                || self.workspaces.temporary(&c.cwd);
            ui.row().gap(8).children(|ui| {
                if c.agent.native() {
                    refresh = ui
                        .button(l.t("desk_refresh"))
                        .outline()
                        .disabled(busy)
                        .clicked();
                }
                if caps.compact == Support::Native {
                    compact = ui
                        .button(l.t("desk_compact"))
                        .disabled(busy)
                        .primary()
                        .clicked();
                }
            });
        }
        if compact {
            self.studio.settings.confirm = true;
        }
        if self.studio.settings.confirm {
            let color = ui.theme().warning;
            ui.text(l.t("desk_compact_warn")).w_fill().text_color(color);
            ui.row().gap(6).children(|ui| {
                if ui.button(l.t("cancel")).ghost().clicked() {
                    self.studio.settings.confirm = false;
                }
                if ui.button(l.t("desk_compact_yes")).primary().clicked() {
                    self.studio.settings.confirm = false;
                    self.measure(true);
                }
            });
        }
        if refresh {
            self.measure(false);
        }
        ui.text(l.t("desk_window_help"))
            .text_size(12)
            .muted()
            .w_fill();
        parts::card(ui, |ui| {
            ui.text(l.t("desk_capabilities")).font_semibold();
            let t = ui.theme();
            for (key, s) in [
                ("desk_inject", caps.inject),
                ("desk_compact", caps.compact),
                ("desk_window", caps.usage),
                ("desk_plan", caps.plan),
                ("desk_fork", caps.fork),
            ] {
                ui.row().gap(8).w_fill().items_center().children(|ui| {
                    ui.text(l.t(key)).w_fill().text_size(13);
                    let (glyph, color) = match s {
                        Support::Native => (I::Check, parts::good(t)),
                        Support::Local => (I::Cube, t.ring),
                        Support::Unknown => (I::Info, t.muted_foreground),
                        Support::No => (I::Minus, t.muted_foreground),
                    };
                    ui.icon(glyph).size(14).text_color(color);
                    ui.text(s.label(l)).text_color(color).text_size(12);
                });
            }
        });
        ui.row().w_fill().children(|ui| {
            ui.text(l.t("desk_mcp")).font_semibold().w_fill();
            ui.text(caps.mcp.label(l)).muted().text_size(12);
        });
        let servers = self
            .current()
            .and_then(|c| c.turns.last())
            .map(|t| t.trace.servers.as_slice())
            .unwrap_or(&[]);
        if servers.is_empty() {
            ui.text(l.t("desk_mcp_unknown")).muted().w_fill();
            for item in self
                .profile(self.agent())
                .servers
                .iter()
                .filter(|it| it.enabled)
            {
                ui.text(&item.name).w_fill();
            }
        } else {
            for (name, status) in servers {
                let status = match status.as_str() {
                    "connected" => l.t("desk_connected"),
                    "disconnected" => l.t("desk_disconnected"),
                    "disabled" => l.t("desk_disabled"),
                    "unknown" => l.t("desk_unknown"),
                    _ => status,
                };
                ui.text(format!("{name}  ·  {status}"))
                    .w_fill()
                    .selectable();
            }
        }
    }
    pub(super) fn stats_view(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        parts::tabs(
            ui,
            l,
            &["desk_agent", "desk_model", "desk_project", "desk_day"],
            &mut self.studio.stats,
        );
        ui.text(l.t("desk_meter_hint"))
            .w_fill()
            .muted()
            .text_size(12);
        let totals = totals(self, self.studio.stats);
        let (mut inputs, mut outputs, mut turns) = (0u64, 0u64, 0u64);
        for row in totals.values() {
            inputs = inputs.saturating_add(row.0);
            outputs = outputs.saturating_add(row.1);
            turns += row.2 as u64;
        }
        tiles(
            ui,
            [
                (l.t("desk_messages"), turns),
                (l.t("desk_input"), inputs),
                (l.t("desk_output"), outputs),
            ],
        );
        let peak = totals
            .values()
            .map(|r| r.0.saturating_add(r.1))
            .max()
            .unwrap_or(0)
            .max(1);
        if totals.is_empty() {
            parts::empty(ui, I::Receipt, l.t("desk_unreported"));
        } else {
            parts::card(ui, |ui| {
                ui.text(l.t(if self.studio.stats == 3 {
                    "desk_usage_chart"
                } else {
                    "desk_total"
                }))
                .font_semibold();
                for (group, (input, output, count, cost, priced)) in totals {
                    let sum = input.saturating_add(output);
                    let price = if priced > 0 {
                        format!("USD {cost:.4} ({priced}/{count})")
                    } else {
                        "—".into()
                    };
                    ui.row().w_fill().gap(12).items_center().children(|ui| {
                        ui.text(&group)
                            .font_medium()
                            .w_fill()
                            .truncate()
                            .tooltip(&group);
                        let w = if ui.window_size().0 < 880. {
                            118.
                        } else {
                            216.
                        };
                        ui.progress(sum as f64 / peak as f64).w(w);
                        ui.text(sum.to_string()).text_size(13).font_semibold();
                    });
                    ui.text(format!(
                        "{}  {input}     {}  {output}     {}  {price}",
                        l.t("desk_input"),
                        l.t("desk_output"),
                        l.t("desk_cost")
                    ))
                    .text_size(12)
                    .muted()
                    .w_fill();
                }
            });
        }
        line(ui);
        ui.text(l.t("desk_quota")).font_semibold();
        let mut found = false;
        for c in &self.data.chats {
            if let Some(t) = c.turns.iter().rev().find(|t| !t.trace.quota.is_empty()) {
                found = true;
                ui.text(format!("{} · {}", c.agent.name(), c.title))
                    .w_fill()
                    .truncate();
                for row in &t.trace.quota {
                    ui.row().w_fill().gap(12).items_center().children(|ui| {
                        ui.text(row).muted().text_size(13);
                        if let Some(f) = quota_fraction(row) {
                            ui.progress(f).w_fill();
                        }
                    });
                }
            }
        }
        if !found {
            ui.text(l.t("desk_unknown")).muted();
        }
        ui.text(l.t("desk_balance_help"))
            .muted()
            .text_size(12)
            .w_fill();
        if ui
            .button(l.t("desk_balance"))
            .outline()
            .disabled(self.studio.working())
            .clicked()
        {
            self.studio.settings.balance.clear();
            self.background(false, |_, lang| balance(lang));
        }
        for b in &self.studio.settings.balance {
            ui.text(b).font_semibold();
        }
    }
}

fn tiles(ui: &mut Ui<'_>, items: [(&str, u64); 3]) {
    let t = ui.theme();
    ui.row().w_fill().gap(9).children(|ui| {
        for (key, number) in items {
            ui.column()
                .w_fill()
                .px(14)
                .py(12)
                .gap(5)
                .rounded(10)
                .bg(crate::chrome::panel_fill(t))
                .border(1, t.border)
                .children(|ui| {
                    ui.text(key).muted().text_size(12).w_fill().truncate();
                    ui.text(number.to_string())
                        .font_semibold()
                        .text_size(21)
                        .w_fill()
                        .truncate();
                });
        }
    });
}

fn quota_fraction(row: &str) -> Option<f64> {
    let n = row
        .split_whitespace()
        .find_map(|v| v.strip_suffix('%')?.parse::<f64>().ok())?;
    n.is_finite().then(|| (n / 100.).clamp(0., 1.))
}

#[test]
fn quotas_use_only_reported_percentages() {
    assert_eq!(quota_fraction("300 min  18.0%   ↻ —"), Some(0.18));
    assert_eq!(quota_fraction("—   ↻ 2026-12-22 09:00"), None);
    assert_eq!(quota_fraction("NaN%"), None);
}
