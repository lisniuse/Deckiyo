use super::{
    transport::{allowed, choices, image, s, tool},
    *,
};
use crate::activity::Status;
use serde_json::{Value as V, json};
use std::process::Command;

#[derive(Default)]
pub(super) struct Claude {
    text: bool,
    thought: bool,
    answered: bool,
    input: u64,
    output: u64,
}
impl Claude {
    fn decision(ch: &mut Channel<'_>, v: &V, allow: bool, input: V) -> Result<(), String> {
        let r = if allow {
            json!({"behavior":"allow","updatedInput":input})
        } else {
            json!({"behavior":"deny","message":ch.cx.lang().t("agent_deny")})
        };
        ch.send(json!({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"],"response":r}}))
    }
}
impl Protocol for Claude {
    fn configure(&self, c: &Context<'_>, cmd: &mut Command) -> Result<(), String> {
        cmd.args([
            "-p",
            "--verbose",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--permission-prompt-tool",
            "stdio",
            "--permission-mode",
            match c.mode() {
                Mode::Edit => "acceptEdits",
                Mode::Yolo => "bypassPermissions",
                _ => "plan",
            },
        ]);
        if let Some(id) = c.session()? {
            cmd.args(["--resume", id]);
        }
        if !c.req.model.is_empty() {
            cmd.arg("--model").arg(&c.req.model);
        }
        if let Some(level) = c.req.effort
            && matches!(level.flag(), "low" | "medium" | "high" | "xhigh" | "max")
        {
            cmd.args(["--effort", level.flag()]);
        }
        for dir in &c.req.extra_dirs {
            cmd.arg("--add-dir").arg(dir);
        }
        Ok(())
    }
    fn start(&mut self, ch: &mut Channel<'_>) -> Result<(), String> {
        let mut content = vec![];
        for path in &ch.cx.launch.images {
            let (mime, data) = image(path, ch.cx.lang())?;
            content.push(
                json!({"type":"image","source":{"type":"base64","media_type":mime,"data":data}}),
            )
        }
        if !ch.cx.req.prompt.is_empty() {
            content.push(json!({"type":"text","text":ch.cx.req.prompt}))
        }
        ch.send(json!({"type":"user","message":{"role":"user","content":content},"parent_tool_use_id":null,"session_id":ch.cx.session()?.unwrap_or_default()}))
    }
    fn read(&mut self, ch: &mut Channel<'_>, v: &V) -> Result<(), String> {
        let c = &ch.cx;
        let msg = &v["message"];
        match s(v, "type") {
            "system" if s(v, "subtype") == "init" => {
                ch.session(s(v, "session_id"))?;
                if c.req.model.is_empty() && !s(v, "model").is_empty() {
                    c.emit(Event::ActualModel(s(v, "model").into()));
                }
                ch.ready = true
            }
            "system" if s(v, "subtype") == "status" => {
                c.emit(Event::Compacting(s(v, "status") == "compacting"))
            }
            "control_cancel_request" => ch.withdraw("request_id", &v["request_id"]),
            "control_request" => {
                let req = &v["request"];
                if s(req, "subtype") != "can_use_tool" {
                    return ch.send(json!({"type":"control_response","response":{"subtype":"error","request_id":v["request_id"],"error":"Unsupported request"}}));
                }
                let name = s(req, "tool_name");
                if name == "AskUserQuestion" {
                    let mut qs = req["input"]["questions"].clone();
                    for (idx, q) in qs
                        .as_array_mut()
                        .ok_or_else(|| ch.error())?
                        .iter_mut()
                        .enumerate()
                    {
                        q["id"] = json!(idx.to_string());
                        q["multi_select"] = json!(q["multiSelect"] == true);
                        q["allow_free_text"] = json!(true);
                    }
                    return ch.ask(v, qs);
                }
                if name == "ExitPlanMode" {
                    return Self::decision(ch, v, false, V::Null);
                }
                ch.approve(v, &format!("{name}\n{}", req["input"]))?;
            }
            "stream_event" if v["parent_tool_use_id"].is_null() => {
                let event = &v["event"];
                match s(event, "type") {
                    "message_start" => {
                        self.text = false;
                        self.thought = false
                    }
                    "content_block_delta" => {
                        let d = &event["delta"];
                        match s(d, "type") {
                            "text_delta" => {
                                self.text = true;
                                self.answered = true;
                                c.emit(Event::Text(s(d, "text").into()))
                            }
                            "thinking_delta" => {
                                self.thought = true;
                                c.emit(Event::Thinking(s(d, "thinking").into()))
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            "assistant" | "user" => {
                for part in msg["content"].as_array().into_iter().flatten() {
                    match s(part, "type") {
                        "text"
                            if s(v, "type") == "assistant"
                                && !self.text
                                && v["parent_tool_use_id"].is_null() =>
                        {
                            self.answered = true;
                            c.emit(Event::Text(s(part, "text").into()))
                        }
                        "thinking" if !self.thought && v["parent_tool_use_id"].is_null() => {
                            c.emit(Event::Thinking(s(part, "thinking").into()))
                        }
                        "tool_use" => tool(
                            c,
                            s(part, "id"),
                            s(part, "name"),
                            &part["input"],
                            &V::Null,
                            Status::Running,
                        ),
                        "tool_result" => tool(
                            c,
                            s(part, "tool_use_id"),
                            "tool",
                            &V::Null,
                            &part["content"],
                            if part["is_error"] == true {
                                Status::Failed
                            } else {
                                Status::Success
                            },
                        ),
                        _ => {}
                    }
                }
                if let (Some(i), Some(o)) = (
                    msg["usage"]["input_tokens"].as_u64(),
                    msg["usage"]["output_tokens"].as_u64(),
                ) {
                    self.input += i;
                    self.output += o;
                    c.emit(Event::Usage(self.input, self.output))
                }
            }
            "result" => {
                if v["is_error"] == true || s(v, "subtype") != "success" {
                    return Err(v["errors"][0]
                        .as_str()
                        .or_else(|| v["result"].as_str())
                        .unwrap_or(c.lang().t("agent_protocol"))
                        .into());
                }
                if !self.answered {
                    c.emit(Event::Text(s(v, "result").into()))
                }
                if let (Some(i), Some(o)) = (
                    v["usage"]["input_tokens"].as_u64(),
                    v["usage"]["output_tokens"].as_u64(),
                ) {
                    c.emit(Event::Usage(i, o))
                }
                ch.done = true
            }
            _ => {}
        }
        Ok(())
    }
    fn reply(&mut self, ch: &mut Channel<'_>, v: &V, a: &[V]) -> Result<(), String> {
        let mut input = v["request"]["input"].clone();
        let allow = if s(&v["request"], "tool_name") == "AskUserQuestion" {
            let mut answers = json!({});
            for (i, q) in input["questions"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let ans = choices(a, &i.to_string());
                if !ans.is_empty() {
                    answers[s(q, "question")] = json!(ans.join(", "))
                }
            }
            input["answers"] = answers;
            input["answers"].as_object().is_some_and(|o| !o.is_empty())
        } else {
            allowed(&ch.cx, a)
        };
        Self::decision(ch, v, allow, input)
    }
    fn cancel(&self) -> Option<V> {
        Some(
            json!({"type":"control_request","request_id":"interrupt","request":{"subtype":"interrupt"}}),
        )
    }
}
