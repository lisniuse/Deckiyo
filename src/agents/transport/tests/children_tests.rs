use super::*;
use crate::agents::children::Change;

fn codex_start(ch: &mut Channel<'_>, out: &Capture) -> codex::Codex {
    let mut p = codex::Codex::default();
    p.read(ch, &json!({"id":2,"result":{"thread":{"id":"root"}}}))
        .unwrap();
    assert_eq!(out.last()["method"], "turn/start");
    p.read(ch, &json!({"id":3,"result":{"turn":{"id":"root-turn"}}}))
        .unwrap();
    p
}

fn codex_spawn(child: &str) -> V {
    json!({
        "method":"item/completed","params":{"threadId":"root","turnId":"root-turn",
        "item":{"type":"collabAgentToolCall","tool":"spawnAgent","status":"completed",
            "id":"spawn","senderThreadId":"root","receiverThreadIds":[child],
            "agentsStates":{} }}
    })
}

fn owner(p: &mut codex::Codex, ch: &mut Channel<'_>, out: &Capture, parent: &str) {
    let read = out.last();
    assert_eq!(read["method"], "thread/read");
    assert_eq!(read["params"]["threadId"], "child");
    assert_eq!(read["params"]["includeTurns"], false);
    p.read(
        ch,
        &json!({"id":read["id"],"result":{"thread":{
            "id":"child","parentThreadId":parent,"status":{"type":"active"}
        }}}),
    )
    .unwrap();
}

fn child_turn(p: &mut codex::Codex, ch: &mut Channel<'_>, out: &Capture, turn: &str, state: &str) {
    let read = out.last();
    assert_eq!(read["method"], "thread/turns/list");
    assert_eq!(read["params"]["threadId"], "child");
    assert_eq!(read["params"]["limit"], 1);
    p.read(ch,&json!({"id":read["id"],"result":{"data":[{"id":turn,"rootTurnId":"root-turn","status":state}]}})).unwrap();
}
fn ticket(rx: &Receiver<Event>) -> u64 {
    rx.try_iter()
        .find_map(|e| {
            if let Event::ChildControl(Change::Register { ticket, .. }) = e {
                Some(ticket)
            } else {
                None
            }
        })
        .unwrap()
}
fn none(out: &Capture) {
    assert!(out.0.lock().unwrap().is_empty());
}

#[test]
fn codex_stops_only_the_confirmed_child_turn_and_waits_for_a_receipt() {
    exchange(Agent::Codex, Mode::Read, |ch, out, rx| {
        let mut p = codex_start(ch, &out);
        p.read(ch, &codex_spawn("child")).unwrap();
        owner(&mut p, ch, &out, "root");
        child_turn(&mut p, ch, &out, "child-turn", "inProgress");
        let id = ticket(&rx);
        assert!(p.children().unwrap().request(ch, id));
        assert!(!p.children().unwrap().request(ch, id));
        owner(&mut p, ch, &out, "root");
        child_turn(&mut p, ch, &out, "child-turn", "inProgress");
        let stop = out.last();
        assert_eq!(stop["method"], "turn/interrupt");
        assert_eq!(
            stop["params"],
            json!({"threadId":"child","turnId":"child-turn"})
        );
        p.read(ch, &json!({"id":stop["id"],"result":{}})).unwrap();
        child_turn(&mut p, ch, &out, "child-turn", "inProgress");
        assert!(
            !rx.try_iter()
                .any(|e| matches!(e,Event::Tool(t) if t.status==Status::Stopped))
        );
        p.read(ch,&json!({"method":"turn/completed","params":{"threadId":"child","turn":{"id":"child-turn","status":"interrupted"}}})).unwrap();
        assert!(rx.try_iter().any(|e|matches!(e,Event::Tool(t) if t.background_id()==Some("agent:child") && t.status==Status::Stopped)));
        assert!(!ch.done);
        assert!(!p.children().unwrap().request(ch, id));
        none(&out);
    });
}

#[test]
fn codex_does_not_promote_raw_commands_unknown_parents_or_foreign_turns() {
    exchange(Agent::Codex, Mode::Read, |ch, out, rx| {
        let mut p = codex_start(ch, &out);
        p.read(ch, &codex_spawn("root")).unwrap();
        let mut wrong = codex_spawn("child");
        wrong["params"]["turnId"] = json!("other");
        p.read(ch, &wrong).unwrap();
        wrong["params"]["turnId"] = json!("root-turn");
        wrong["params"]["item"]["senderThreadId"] = json!("other");
        p.read(ch, &wrong).unwrap();
        p.read(ch,&json!({"method":"turn/started","params":{"threadId":"other","turn":{"id":"other-turn"}}})).unwrap();
        p.read(ch,&json!({"method":"item/completed","params":{"threadId":"root","turnId":"root-turn",
            "item":{"type":"commandExecution","id":"agent:child","command":"spawnAgent","receiverThreadIds":["child"]}}})).unwrap();
        none(&out);
        p.read(ch, &codex_spawn("child")).unwrap();
        owner(&mut p, ch, &out, "unrelated");
        none(&out);
        assert!(
            !rx.try_iter()
                .any(|e| matches!(e, Event::ChildControl(Change::Register { .. })))
        );
        assert!(!ch.done);
    });
}

#[test]
fn codex_rechecks_ownership_and_rejects_a_turn_replaced_before_stop() {
    for changed in ["owner", "new turn", "already completed", "unknown method"] {
        exchange(Agent::Codex, Mode::Read, |ch, out, rx| {
            let mut p = codex_start(ch, &out);
            p.read(ch, &codex_spawn("child")).unwrap();
            owner(&mut p, ch, &out, "root");
            child_turn(&mut p, ch, &out, "child-turn", "inProgress");
            let id = ticket(&rx);
            assert!(p.children().unwrap().request(ch, id));
            if changed == "unknown method" {
                let read = out.last();
                p.read(ch, &json!({"id":read["id"],"error":{"code":-32601}}))
                    .unwrap();
                assert!(
                    rx.try_iter()
                        .any(|e| matches!(e,Event::ChildControl(Change::Refused(t)) if t==id))
                );
            } else if changed == "owner" {
                owner(&mut p, ch, &out, "other");
            } else {
                owner(&mut p, ch, &out, "root");
                if changed == "new turn" {
                    child_turn(&mut p, ch, &out, "replacement", "inProgress");
                } else {
                    child_turn(&mut p, ch, &out, "child-turn", "completed");
                }
            }
            none(&out);
            assert!(!ch.done);
        });
    }
}

#[test]
fn claude_stops_a_bound_local_agent_and_preserves_the_parent() {
    exchange(Agent::Claude, Mode::Read, |ch, out, rx| {
        let mut p = claude::Claude::default();
        p.read(
            ch,
            &json!({"type":"system","subtype":"init","session_id":"root"}),
        )
        .unwrap();
        let start = json!({"type":"system","subtype":"task_started","task_type":"local_agent",
            "spawn_depth":1,"session_id":"root","task_id":"task-1","tool_use_id":"launch"});
        for (key, value) in [
            ("task_type", json!("local_bash")),
            ("session_id", json!("other")),
            ("task_id", json!("root")),
            ("spawn_depth", json!(2)),
            ("tool_use_id", V::Null),
        ] {
            let mut bad = start.clone();
            bad[key] = value;
            p.read(ch, &bad).unwrap();
        }
        assert!(
            !rx.try_iter()
                .any(|e| matches!(e, Event::ChildControl(Change::Register { .. })))
        );
        p.read(ch, &start).unwrap();
        let id = ticket(&rx);
        assert!(p.children().unwrap().request(ch, id));
        let stop = out.last();
        assert_eq!(
            stop["request"],
            json!({"subtype":"stop_task","task_id":"task-1"})
        );
        p.read(ch,&json!({"type":"control_response","response":{"request_id":stop["request_id"],"subtype":"error"}})).unwrap();
        assert!(
            rx.try_iter()
                .any(|e| matches!(e,Event::ChildControl(Change::Refused(t)) if t==id))
        );
        assert!(p.children().unwrap().request(ch, id));
        let retried = out.last();
        p.read(ch,&json!({"type":"control_response","response":{"request_id":retried["request_id"],"subtype":"success"}})).unwrap();
        assert!(
            !rx.try_iter()
                .any(|e| matches!(e,Event::Tool(t) if t.status==Status::Stopped))
        );
        p.read(ch,&json!({"type":"system","subtype":"task_notification","session_id":"root","task_id":"task-1","status":"stopped"})).unwrap();
        assert!(
            rx.try_iter()
                .any(|e| matches!(e,Event::Tool(t) if t.status==Status::Stopped))
        );
        assert!(!p.children().unwrap().request(ch, id));
        assert!(!ch.done);
        none(&out);
    });
}

#[test]
fn opencode_closes_only_a_running_direct_child_with_negotiated_close_support() {
    for close in [false, true] {
        exchange(Agent::OpenCode, Mode::Read, |ch, out, rx| {
            let mut p = acp::Acp::default();
            let capabilities = if close {
                json!({"sessionCapabilities":{"close":{}}})
            } else {
                json!({})
            };
            p.read(
                ch,
                &json!({"id":1,"result":{"protocolVersion":1,"agentCapabilities":capabilities}}),
            )
            .unwrap();
            assert_eq!(out.last()["method"], "session/new");
            p.read(
                ch,
                &json!({"id":2,"result":{
                    "sessionId":"parent","configOptions":[{"id":"mode","category":"mode",
                    "currentValue":"plan","options":[{"value":"plan"},{"value":"build"}]}]
                }}),
            )
            .unwrap();
            assert_eq!(out.last()["method"], "session/prompt");
            let start = json!({"method":"_opencode/session/child_update","params":{"rootSessionId":"parent",
                "parentSessionId":"parent","childSessionId":"child","type":"status","status":"running"}});
            for (field, value) in [
                ("rootSessionId", json!("other")),
                ("parentSessionId", json!("nested")),
                ("childSessionId", json!("parent")),
                ("status", json!("created")),
                ("_meta", json!({"isReplay":true})),
                ("type", json!("update")),
            ] {
                let mut foreign = start.clone();
                foreign["params"][field] = value;
                p.read(ch, &foreign).unwrap();
            }
            assert!(
                !rx.try_iter()
                    .any(|e| matches!(e, Event::ChildControl(Change::Register { .. })))
            );
            p.read(ch, &start).unwrap();
            if !close {
                assert!(p.children().is_none());
                none(&out);
                return;
            }
            let id = ticket(&rx);
            assert!(p.children().unwrap().request(ch, id));
            let request = out.last();
            assert_eq!(request["method"], "session/close");
            assert_eq!(request["params"], json!({"sessionId":"child"}));
            p.read(ch, &json!({"id":request["id"],"result":{}}))
                .unwrap();
            assert!(
                !rx.try_iter()
                    .any(|e| matches!(e,Event::Tool(t) if t.status==Status::Stopped))
            );
            let mut finished = start;
            finished["params"]["status"] = json!("interrupted");
            p.read(ch, &finished).unwrap();
            assert!(!p.children().unwrap().request(ch, id));
            assert!(
                rx.try_iter()
                    .any(|e| matches!(e,Event::Tool(t) if t.status==Status::Stopped))
            );
            assert!(!ch.done);
        });
    }
}

#[test]
fn codex_child_usage_is_bound_to_the_confirmed_turn_and_does_not_change_stop_grants() {
    exchange(Agent::Codex, Mode::Read, |ch, out, rx| {
        let mut p = codex_start(ch, &out);
        let usage = |id: &str, turn: &str, total: u64| {
            json!({
                "method":"thread/tokenUsage/updated",
                "params":{"threadId":id,"turnId":turn,"tokenUsage":{
                    "total":{"totalTokens":total},
                    "last":{"inputTokens":3,"outputTokens":4,"totalTokens":7}
                }}
            })
        };
        p.read(ch, &codex_spawn("child")).unwrap();
        p.read(ch, &usage("child", "child-turn", 1)).unwrap();
        owner(&mut p, ch, &out, "root");
        child_turn(&mut p, ch, &out, "child-turn", "inProgress");
        p.read(ch, &usage("other", "child-turn", 2)).unwrap();
        p.read(ch, &usage("child", "other-turn", 3)).unwrap();
        p.read(ch, &usage("root", "root-turn", 123456)).unwrap();
        for total in [28, 28, 34] {
            p.read(ch, &usage("child", "child-turn", total)).unwrap();
        }
        let mut activity = crate::activity::Activity::default();
        let mut grants = vec![];
        let mut parent = vec![];
        for event in rx.try_iter() {
            match event {
                Event::ChildControl(Change::Register { ticket, .. }) => grants.push(ticket),
                Event::Usage(i, o) => parent.push((i, o)),
                Event::Tool(t) => activity.append(t),
                _ => {}
            }
        }
        let usage = activity
            .tools
            .iter()
            .filter_map(|t| t.child_usage.as_deref())
            .collect::<Vec<_>>();
        assert_eq!(usage.len(), 1);
        assert!(usage[0].label(crate::Lang::En).contains("34 tokens"));
        assert_eq!(parent, [(3, 4)]);
        assert_eq!(grants.len(), 1);
        assert!(p.children().unwrap().request(ch, grants[0]));
        assert_eq!(out.last()["method"], "thread/read");
    });
}
#[test]
fn claude_separates_task_progress_from_result_and_parent_context() {
    exchange(Agent::Claude, Mode::Read, |ch, out, rx| {
        let mut p = claude::Claude::default();
        p.read(
            ch,
            &json!({"type":"system","subtype":"init","session_id":"root"}),
        )
        .unwrap();
        p.read(
            ch,
            &json!({"type":"assistant","session_id":"root","message":{"role":"assistant","content":[
            {"type":"tool_use","id":"launch","name":"Agent","input":{"description":"Test"}},
            {"type":"tool_use","id":"bash","name":"Bash","input":{}}
        ],"usage":{"input_tokens":2,"output_tokens":4}}}),
        )
        .unwrap();
        p.read(ch,&json!({"type":"assistant","session_id":"root","parent_tool_use_id":"launch","message":{"role":"assistant",
            "content":[{"type":"text","text":"nested"}],"usage":{"input_tokens":700,"output_tokens":5}}})).unwrap();
        p.read(ch,&json!({"type":"system","subtype":"task_started","task_id":"task-1","tool_use_id":"launch","session_id":"root","task_type":"local_agent"})).unwrap();
        for (session, sub, count) in [
            ("root", "task_progress", 20),
            ("root", "task_progress", 20),
            ("root", "task_notification", 85),
            ("root", "task_progress", 1111),
            ("other", "task_notification", 9999),
        ] {
            p.read(
                ch,
                &json!({"type":"system","subtype":sub,"session_id":session,"task_id":"task-1",
                "status":"completed","tool_use_id":"launch","usage":{"total_tokens":count}}),
            )
            .unwrap();
        }
        for id in ["launch", "bash"] {
            p.read(
                ch,
                &json!({"type":"user","session_id":"root","message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":id,"content":"done"}]},
                "tool_use_result":{"agentId":"task-1","status":"completed","totalTokens":63,
                    "usage":{"input_tokens":43,"output_tokens":20}}}),
            )
            .unwrap();
        }
        let mut activity = crate::activity::Activity::default();
        let mut parent = vec![];
        let mut grants = vec![];
        for event in rx.try_iter() {
            match event {
                Event::ChildControl(Change::Register { ticket, .. }) => grants.push(ticket),
                Event::Usage(i, o) => parent.push((i, o)),
                Event::Tool(t) => activity.append(t),
                _ => {}
            }
        }
        assert_eq!(parent, [(2, 4)]);
        assert_eq!(activity.tools.len(), 3);
        let label = |i: usize| {
            activity.tools[i]
                .child_usage
                .as_ref()
                .map(|u| u.label(crate::Lang::En))
        };
        assert!(label(0).unwrap().contains("63 tokens"));
        assert!(label(1).is_none());
        assert!(label(2).unwrap().contains("85 tokens"));
        assert_eq!(activity.tools[2].status, Status::Success);
        assert_eq!(grants.len(), 1);
        assert!(!p.children().unwrap().request(ch, grants[0]));
        none(&out);
    });
}
