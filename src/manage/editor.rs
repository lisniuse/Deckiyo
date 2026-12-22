use super::*;

const DAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
const LABELS: [&str; 7] = [
    "mon_label",
    "tue_label",
    "wed_label",
    "thu_label",
    "fri_label",
    "sat_label",
    "sun_label",
];

pub(super) struct Editor {
    pub original: V,
    pub(super) folder: Option<PathBuf>,
    copy: bool,
    delivery: &'static str,
    pub(super) current_session: Option<String>,
    pub(super) temporary: bool,
    name: String,
    mode: &'static str,
    text: String,
    extra: String,
    env: String,
    days: [bool; 7],
    time: String,
    interval: String,
    date: String,
    active: bool,
    auto: bool,
    missed: &'static str,
}
fn part<'a>(rule: &'a str, key: &str) -> Option<&'a str> {
    rule.split(';')
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}
fn clock(rule: &str) -> String {
    format!(
        "{:0>2}:{:0>2}",
        part(rule, "BYHOUR").unwrap_or("0"),
        part(rule, "BYMINUTE").unwrap_or("0")
    )
}
pub(super) fn summary(rule: &str, l: Lang) -> String {
    match part(rule, "FREQ").unwrap_or("") {
        "WEEKLY" => {
            let days = part(rule, "BYDAY")
                .unwrap_or_default()
                .split(',')
                .filter_map(|d| DAYS.iter().position(|x| *x == d))
                .map(|i| l.t(LABELS[i]))
                .collect::<Vec<_>>();
            let label = if days.len() == 7 {
                l.t("task_daily").to_string()
            } else {
                days.join(" ")
            };
            format!("{label}  ·  {}", clock(rule))
        }
        "HOURLY" => format!(
            "{} {} {}  ·  {}",
            l.t("task_every"),
            part(rule, "INTERVAL").unwrap_or("1"),
            l.t("task_hours"),
            clock(rule)
        ),
        "ONCE" => format!(
            "{}  ·  {}",
            l.t("task_once"),
            part(rule, "AT").unwrap_or_default().replace('T', " ")
        ),
        "CRON" => format!("Cron  ·  {}", part(rule, "EXPR").unwrap_or_default()),
        _ => rule.to_owned(),
    }
}
impl Editor {
    pub fn new(page: &str, row: V) -> Self {
        let rule = val(&row, "rrule");
        let mut edit = Self {
            name: val(&row, "name").into(),
            text: val(&row, "prompt").into(),
            mode: match page {
                SKILLS => "global",
                MCP => "http",
                _ => "task_daily",
            },
            extra: String::new(),
            env: String::new(),
            days: [true, true, true, true, true, false, false],
            time: "09:00".into(),
            interval: "1".into(),
            date: String::new(),
            active: row["status"] == "active",
            auto: row["auto_approve"] == true,
            missed: if row.is_null() {
                "ask"
            } else {
                policy::missed_policy(&row)
            },
            original: row.clone(),
            folder: None,
            copy: false,
            delivery: delivery::existing(&row),
            current_session: None,
            temporary: false,
        };
        if !rule.is_empty() {
            edit.time = clock(rule);
            edit.mode = match part(rule, "FREQ") {
                Some("WEEKLY") => {
                    let values = part(rule, "BYDAY").unwrap_or_default();
                    edit.days = DAYS.map(|d| values.split(',').any(|x| x == d));
                    if edit.days.iter().all(|x| *x) {
                        "task_daily"
                    } else {
                        "task_weekly"
                    }
                }
                Some("HOURLY")
                    if part(rule, "BYDAY").is_none() && part(rule, "BYHOUR").is_some() =>
                {
                    edit.interval = part(rule, "INTERVAL").unwrap_or("1").into();
                    "task_hourly"
                }
                Some("ONCE")
                    if part(rule, "AT").is_some_and(|s| s.len() == 16 && s.contains('T')) =>
                {
                    let (date, time) = part(rule, "AT").unwrap().split_once('T').unwrap();
                    edit.date = date.into();
                    edit.time = time.into();
                    "task_once"
                }
                Some("CRON") => {
                    edit.extra = part(rule, "EXPR").unwrap_or_default().into();
                    "task_cron"
                }
                _ => "task_keep",
            };
        }
        edit
    }
    pub(super) fn from_draft(d: crate::agents::ScheduleDraft) -> Self {
        let mut editor = Self::new(TASKS, V::Null);
        editor.folder = Some(d.folder);
        editor.name = d.label;
        editor.text = d.prompt;
        editor.time = d.time;
        editor.copy = d.copy;
        editor.mode = if d.weekdays {
            "task_weekly"
        } else {
            "task_daily"
        };
        editor.delivery = delivery::FIXED;
        editor
    }
    pub(super) fn schedule_draft(&self, root: &Path) -> Option<crate::agents::ScheduleDraft> {
        let weekdays = match self.mode {
            "task_daily" => false,
            "task_weekly" if self.days == [true, true, true, true, true, false, false] => true,
            "task_weekly" if self.days.iter().all(|d| *d) => false,
            _ => return None,
        };
        let paths = rows(&self.original["cwds"]);
        let folder = match paths {
            [] => self.folder.clone().unwrap_or_else(|| root.into()),
            [path] => PathBuf::from(path.as_str()?),
            _ => return None,
        };
        Some(crate::agents::ScheduleDraft {
            label: self.name.clone(),
            prompt: self.text.clone(),
            folder,
            time: self.time.clone(),
            weekdays,
            copy: self.copy || !self.original.is_null(),
        })
    }
    fn rule(&self) -> Option<String> {
        if self.mode == "task_keep" {
            return Some(val(&self.original, "rrule").into());
        }
        if self.mode == "task_cron" {
            return (!self.extra.is_empty() && !self.extra.contains(';'))
                .then(|| format!("FREQ=CRON;EXPR={}", self.extra.trim()));
        }
        let (hour, min) = self.time.trim().split_once(':')?;
        let h = hour.parse::<u8>().ok()?;
        let m = min.parse::<u8>().ok()?;
        if h > 23 || m > 59 {
            return None;
        }
        let tail = format!("BYHOUR={h};BYMINUTE={m}");
        match self.mode {
            "task_hourly" => {
                let n = self.interval.parse::<u32>().ok()?;
                (n > 0).then(|| format!("FREQ=HOURLY;INTERVAL={n};{tail}"))
            }
            "task_once" => {
                let date = self.date.trim();
                (date.len() == 10 && date.bytes().all(|c| c.is_ascii_digit() || c == b'-'))
                    .then(|| format!("FREQ=ONCE;AT={date}T{h:02}:{m:02}"))
            }
            _ => {
                let days = DAYS
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| self.mode == "task_daily" || self.days[*i])
                    .map(|(_, d)| *d)
                    .collect::<Vec<_>>();
                (!days.is_empty()).then(|| format!("FREQ=WEEKLY;BYDAY={};{tail}", days.join(",")))
            }
        }
    }
    pub(super) fn build(&self, page: &str, root: &Path) -> Option<Action> {
        let name = self.name.trim();
        let text = self.text.trim();
        if text.is_empty() || (page != SKILLS && name.is_empty()) {
            return None;
        }
        let mut item = json!({"name":name});
        let (verb, data) = match page {
            SKILLS => {
                item["name"] = text.into();
                ("skill_install", json!({"source":text,"scope":self.mode}))
            }
            MCP => {
                if segment(name).is_err()
                    || (self.mode != "stdio"
                        && !text.starts_with("https://")
                        && !text.starts_with("http://"))
                {
                    return None;
                }
                if self.mode != "stdio"
                    && !self
                        .env
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'_')
                {
                    return None;
                }
                (
                    "mcp_add",
                    json!({"transport":self.mode,"target":text,"args":self.extra,"env":self.env}),
                )
            }
            _ => {
                let mut body = json!({"name":name,"prompt":text,"rrule":self.rule()?,"status":if self.active && !self.copy{"active"}else{"paused"}});
                if matches!(self.delivery, delivery::FRESH | delivery::FIXED)
                    && self.auto != (self.original["auto_approve"] == true)
                {
                    body["auto_approve"] = self.auto.into();
                }
                if self.original.is_null() {
                    body["cwds"] = json!([self.folder.as_deref().unwrap_or(root)]);
                    ("task_add", body)
                } else {
                    item = self.original.clone();
                    if self.original["revision"].is_number() {
                        body["expected_revision"] = self.original["revision"].clone();
                    }
                    ("task_edit", body)
                }
            }
        };
        if page == TASKS {
            item["_delivery"] = self.delivery.into();
            if !self.missed.is_empty()
                && self.missed != policy::missed_policy(&self.original)
                && (!self.original.is_null() || self.missed != "ask")
            {
                item["_new_policy"] = self.missed.into();
            }
            if self.delivery == delivery::CURRENT {
                item["_session"] = json!(self.current_session);
            }
        }
        Some(Action { verb, item, data })
    }
    pub(super) fn proposal(page: &str, input: &V, original: V, root: &Path) -> Option<Action> {
        let mut e = Self::new(page, original);
        if page == TASKS {
            e.delivery = match val(input, "delivery") {
                "dedicated" => delivery::FIXED,
                "current" => delivery::CURRENT,
                "new" => delivery::FRESH,
                "" => e.delivery,
                _ => return None,
            };
        }
        if let Some(name) = input["name"].as_str() {
            e.name = name.into();
        }
        match page {
            SKILLS => {
                e.text = val(input, "source").into();
                e.mode = match val(input, "scope") {
                    "project" => "project",
                    "global" | "" => "global",
                    _ => return None,
                };
            }
            MCP => {
                e.mode = match val(input, "transport") {
                    "http" => "http",
                    "stdio" => "stdio",
                    "sse" => "sse",
                    _ => return None,
                };
                e.text = val(input, "target").into();
                if e.mode != "stdio"
                    && (e.text.contains(['@', '?', '#']) || e.text.chars().any(char::is_whitespace))
                {
                    return None;
                }
                e.env = val(input, "token_env").into();
                if !input["args"].is_null() {
                    let args = input["args"]
                        .as_array()?
                        .iter()
                        .map(|v| {
                            v.as_str()
                                .filter(|s| !s.is_empty() && !s.contains(['\r', '\n']))
                        })
                        .collect::<Option<Vec<_>>>()?;
                    e.extra = args.join("\n");
                }
                if (e.mode != "stdio" && !e.extra.is_empty())
                    || (e.mode == "stdio" && !e.env.is_empty())
                {
                    return None;
                }
            }
            _ => {
                if let Some(text) = input["prompt"].as_str() {
                    e.text = text.into();
                }
                if let Some(on) = input["active"].as_bool() {
                    e.active = on;
                }
                if let Some(freq) = input["frequency"].as_str() {
                    e.mode = match freq {
                        "daily" => "task_daily",
                        "weekly" => {
                            let days = input["days"].as_array()?;
                            if days
                                .iter()
                                .any(|d| !DAYS.contains(&d.as_str().unwrap_or("")))
                            {
                                return None;
                            }
                            e.days = DAYS.map(|d| days.iter().any(|v| v == d));
                            "task_weekly"
                        }
                        "once" => {
                            e.date = val(input, "date").into();
                            chrono::NaiveDate::parse_from_str(&e.date, "%Y-%m-%d").ok()?;
                            "task_once"
                        }
                        "hourly" => {
                            e.interval = input["interval"].as_u64()?.to_string();
                            "task_hourly"
                        }
                        "cron" => {
                            e.extra = val(input, "cron").trim().into();
                            "task_cron"
                        }
                        _ => return None,
                    };
                    e.time = val(input, "time").into();
                    if freq == "hourly" && e.time.is_empty() {
                        e.time = "00:00".into();
                    }
                } else if e.original.is_null()
                    || ["time", "days", "interval", "date", "cron"]
                        .iter()
                        .any(|k| !input[*k].is_null())
                {
                    return None;
                }
            }
        }
        e.build(page, root)
    }
    pub fn draw(
        &mut self,
        ui: &mut Ui<'_>,
        page: &str,
        l: Lang,
        root: &Path,
        busy: bool,
        project: bool,
    ) -> (bool, Option<Action>) {
        let mut cancel = false;
        let mut save = None;
        let label = |ui: &mut Ui<'_>, key| {
            ui.text(l.t(key)).font_medium().text_size(13);
        };
        ui.scroll().fill().px(26).py(18).gap(10).children(|ui| {
            if self.copy {
                let warning = ui.theme().warning;
                ui.text(l.t("schedule_copy"))
                    .w_fill()
                    .text_size(13)
                    .text_color(warning);
            }
            if page != SKILLS {
                label(ui, "manage_name");
                ui.text_input(&mut self.name)
                    .w_fill()
                    .aria_label(l.t("manage_name"))
                    .autofocus();
            }
            match page {
                SKILLS => {
                    label(ui, "skill_source");
                    ui.text_input(&mut self.text)
                        .placeholder(l.t("skill_hint"))
                        .autofocus()
                        .w_fill();
                    label(ui, "skill_scope");
                    if project {
                        ui.select(
                            &mut self.mode,
                            &[
                                ("global", l.t("skill_global")),
                                ("project", l.t("skill_project")),
                            ],
                        )
                        .w(226);
                    } else {
                        self.mode = "global";
                        ui.text(l.t("skill_global")).font_medium();
                        ui.text(l.t("review_workspace"))
                            .muted()
                            .w_fill()
                            .text_size(12);
                    }
                    ui.text(l.t("skill_note")).w_fill().muted();
                }
                MCP => {
                    label(ui, "mcp_type");
                    ui.select(
                        &mut self.mode,
                        &[
                            ("http", "Streamable HTTP"),
                            ("sse", "SSE"),
                            ("stdio", l.t("mcp_stdio")),
                        ],
                    )
                    .w(226);
                    let local = self.mode == "stdio";
                    label(ui, if local { "mcp_exe" } else { "endpoint" });
                    ui.text_input(&mut self.text)
                        .w_fill()
                        .placeholder(l.t(if local {
                            "mcp_exe_hint"
                        } else {
                            "mcp_url_hint"
                        }));
                    if local {
                        label(ui, "mcp_args");
                        ui.textarea(&mut self.extra).multiline(4).w_fill();
                    } else {
                        label(ui, "mcp_env");
                        ui.text_input(&mut self.env)
                            .w_fill()
                            .placeholder(l.t("mcp_env_hint"));
                    }
                    ui.text(l.t("mcp_note")).muted().w_fill();
                }
                _ => {
                    label(ui, "task_delivery");
                    if self.temporary && self.original.is_null() {
                        self.delivery = delivery::FIXED;
                        ui.text(l.t("task_temp_fixed"))
                            .muted()
                            .w_fill()
                            .text_size(13);
                    } else {
                        let mut options = vec![(delivery::FIXED, l.t(delivery::FIXED))];
                        if delivery::existing(&self.original) == delivery::KEEP {
                            options.push((delivery::KEEP, l.t(delivery::KEEP)));
                        }
                        if self.current_session.is_some() {
                            options.push((delivery::CURRENT, l.t(delivery::CURRENT)));
                        }
                        options.push((delivery::FRESH, l.t(delivery::FRESH)));
                        if !options.iter().any(|(k, _)| *k == self.delivery) {
                            self.delivery = delivery::existing(&self.original);
                        }
                        ui.select(&mut self.delivery, &options).w(275);
                        let hint = match self.delivery {
                            delivery::FIXED => "task_fixed_hint",
                            delivery::FRESH => "task_fresh_hint",
                            _ => "task_current_hint",
                        };
                        ui.text(l.t(hint)).muted().text_size(12).w_fill();
                    }
                    label(ui, "task_directory");
                    let paths = rows(&self.original["cwds"])
                        .iter()
                        .filter_map(V::as_str)
                        .collect::<Vec<_>>()
                        .join("\n");
                    let directory = if self.original.is_null() {
                        self.folder.as_deref().unwrap_or(root).display().to_string()
                    } else if paths.is_empty() {
                        l.t("task_default_root").into()
                    } else {
                        paths
                    };
                    ui.text(directory)
                        .selectable()
                        .muted()
                        .w_fill()
                        .text_size(13);
                    label(ui, "task_prompt");
                    ui.textarea(&mut self.text)
                        .multiline(4)
                        .w_fill()
                        .aria_label(l.t("task_prompt"));
                    label(ui, "task_frequency");
                    let mut options = [
                        "task_daily",
                        "task_weekly",
                        "task_hourly",
                        "task_once",
                        "task_cron",
                    ]
                    .map(|k| (k, l.t(k)))
                    .to_vec();
                    if !self.original.is_null() {
                        options.push(("task_keep", l.t("task_keep")));
                    }
                    ui.row().w_fill().gap(10).children(|ui| {
                        ui.select(&mut self.mode, &options).w(166);
                        if self.mode == "task_hourly" {
                            ui.text_input(&mut self.interval).w(54);
                            ui.text(l.t("task_hours")).muted();
                        }
                        if self.mode == "task_once" {
                            ui.text_input(&mut self.date)
                                .w(136)
                                .placeholder("YYYY-MM-DD");
                        }
                        if self.mode == "task_cron" {
                            ui.text_input(&mut self.extra)
                                .placeholder("0 9 * * 1-5")
                                .w_fill();
                        } else if self.mode != "task_keep" {
                            ui.text_input(&mut self.time).w(85).placeholder("HH:MM");
                            ui.text(l.t("task_local")).muted().text_size(12);
                        }
                    });
                    if self.mode == "task_weekly" {
                        ui.row().w_fill().gap(10).children(|ui| {
                            for (day, label) in self.days.iter_mut().zip(LABELS) {
                                ui.checkbox(day, l.t(label));
                            }
                        });
                    }
                    if self.mode == "task_keep" {
                        ui.text(val(&self.original, "rrule")).w_fill().muted();
                    }
                    ui.row().w_fill().gap(10).children(|ui| {
                        ui.text(l.t("task_permission")).text_size(13).w_fill();
                        if matches!(self.delivery, delivery::CURRENT | delivery::KEEP) {
                            ui.text(l.t("task_inherit")).muted().text_size(13);
                        } else {
                            let mut mode = policy::posture(self.auto);
                            ui.select(
                                &mut mode,
                                &[
                                    ("ask", l.t("task_ask")),
                                    ("full_access", l.t("task_auto_approve")),
                                ],
                            )
                            .aria_label(l.t("task_permission"))
                            .w(220);
                            self.auto = mode == "full_access";
                        }
                    });
                    if self.auto && matches!(self.delivery, delivery::FIXED | delivery::FRESH) {
                        let danger = ui.theme().danger;
                        ui.text(l.t("task_auto_warning"))
                            .text_color(danger)
                            .w_fill()
                            .text_size(12);
                    }
                    ui.row().w_fill().gap(10).children(|ui| {
                        ui.text(l.t("task_missed")).text_size(13).w_fill();
                        let mut options = ["ask", "skip", "run_once"]
                            .map(|k| (k, l.t(policy::policy_label(k))))
                            .to_vec();
                        if policy::missed_policy(&self.original).is_empty()
                            && !self.original.is_null()
                        {
                            options.insert(0, ("", l.t("task_missed_default")));
                        }
                        ui.select(&mut self.missed, &options)
                            .aria_label(l.t("task_missed"))
                            .w(220);
                    });
                    ui.switch(&mut self.active, l.t("task_activate"))
                        .disabled(self.copy);
                    ui.text(l.t("task_note"))
                        .muted()
                        .w_fill()
                        .text_size(13)
                        .line_height(21);
                }
            }
            line(ui);
            ui.row().w_fill().gap(8).children(|ui| {
                ui.spacer();
                cancel = ui.button(l.t("cancel")).ghost().disabled(busy).clicked();
                let next = self.build(page, root);
                if ui
                    .button(l.t("save"))
                    .primary()
                    .disabled(next.is_none() || busy)
                    .clicked()
                {
                    save = next;
                }
            });
        });
        (cancel, save)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedule_forms_round_trip() {
        for rule in [
            "FREQ=ONCE;AT=2099-12-31T09:05",
            "FREQ=WEEKLY;BYDAY=MO,WE,FR;BYHOUR=17;BYMINUTE=30",
            "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR,SA,SU;BYHOUR=9;BYMINUTE=0",
            "FREQ=HOURLY;INTERVAL=2;BYHOUR=9;BYMINUTE=30",
            "FREQ=HOURLY;INTERVAL=6;BYDAY=MO",
            "FREQ=CRON;EXPR=0 9 * * 1-5",
        ] {
            let edit = Editor::new(TASKS, json!({"rrule":rule}));
            assert_eq!(edit.rule().as_deref(), Some(rule));
        }
        let mut edit = Editor::new(TASKS, V::Null);
        assert!(!edit.active);
        edit.time = "24:00".into();
        assert!(edit.rule().is_none());
        edit.time = "23:60".into();
        assert!(edit.rule().is_none());
    }
}
