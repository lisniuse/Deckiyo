//! Standalone offline binary used only in the ignored cli_lifecycle test.
//! No external commands, real providers or package manager calls.
use std::{
    env, fs,
    io::{self, BufRead},
    path::Path,
};

fn main() {
    let exe = env::current_exe().unwrap().canonicalize().unwrap();
    let args = env::args().skip(1).collect::<Vec<_>>();
    let root = exe
        .ancestors()
        .find(|p| fs::read(p.join(".fixture")).as_deref().ok() == Some(b"synthetic".as_slice()))
        .unwrap();
    assert!(root.starts_with(env::temp_dir().canonicalize().unwrap()));
    let package = root
        .join(if cfg!(windows) {
            "node_modules/@openai/codex"
        } else {
            "lib/node_modules/@openai/codex"
        })
        .join("package.json");
    match exe.file_stem().unwrap().to_str().unwrap() {
        "node" => {
            assert_eq!(args[1], "install");
            assert_eq!(args[2], "--global");
            assert_eq!(args[3], "--prefix");
            assert_eq!(Path::new(&args[4]), root);
            assert!(
                args.iter()
                    .any(|a| a == "--registry=https://registry.npmjs.org/")
            );
            assert!(env::var_os("NPM_TOKEN").is_none());
            assert!(env::var_os("NODE_OPTIONS").is_none());
            assert_eq!(args.last().unwrap(), "@openai/codex@1.1.0");
            assert!(fs::read_to_string(&package).unwrap().contains("1.0.0"));
            fs::write(package, br#"{"name":"@openai/codex","version":"1.1.0"}"#).unwrap();
        }
        "codex" => {
            assert_eq!(args, ["--version"]);
            println!(
                "codex-cli {}",
                if fs::read_to_string(package).unwrap().contains("1.1.0") {
                    "1.1.0"
                } else {
                    "1.0.0"
                }
            );
        }
        "muse" if args == ["--version"] => println!("muse 1.5.5-R100.1"),
        "muse" => {
            assert_eq!(args[0], "acp");
            assert_eq!(env::var("MUSE_DISABLE_APPROVAL_JUDGE").unwrap(), "1");
            assert_eq!(env::var("MUSE_NO_AUTO_UPDATE").unwrap(), "1");
            let discovery = args.len() == 2;
            if discovery {
                assert_eq!(args[1], "--no-session-log");
                assert_ne!(env::current_dir().unwrap().canonicalize().unwrap(), root);
            }
            let mut confirmed = false;
            let mut effort = false;
            let reply = |id: usize, value: &str| {
                println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{value}}}"#)
            };
            let update = |body: &str| {
                println!(
                    r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"fixture-chat","update":{body}}}}}"#
                )
            };
            let options = |level: &str| {
                r#"{"sessionId":"fixture-chat","configOptions":[{"type":"select","id":"permission","category":"mode","currentValue":"promptUnmatched","options":[{"value":"promptUnmatched"},{"value":"allowAll"}]},{"id":"model","type":"select","category":"model","currentValue":"fixture/code","options":[{"value":"fixture/code"},{"value":"other","requiresAuthentication":true}]},{"id":"effort","category":"thought_level","type":"select","currentValue":"$LEVEL","options":[{"value":"low"},{"value":"medium"},{"value":"ultra"}]}]}"#.replace("$LEVEL",level)
            };
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                if line.contains(r#""method":"initialize""#) {
                    reply(
                        1,
                        r#"{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}"#,
                    );
                } else if line.contains("session/new") || line.contains("session/load") {
                    reply(2, &options("low"));
                } else if line.contains("session/set_config_option") && line.contains("permission")
                {
                    assert!(line.contains("promptUnmatched"));
                    confirmed = true;
                    reply(6, &options("low"));
                } else if line.contains("session/set_config_option") && line.contains("effort") {
                    assert!(confirmed && line.contains("ultra"));
                    effort = true;
                    reply(5, &options("ultra"));
                } else if line.contains("session/prompt") {
                    assert!(confirmed);
                    if discovery {
                        assert!(line.contains("Reply with OK only."));
                    } else {
                        assert!(effort);
                    }
                    if line.contains("/compact") {
                        update(
                            r#"{"sessionUpdate":"tool_call","toolCallId":"cmp","status":"in_progress","_meta":{"dev.muse":{"compaction":{}}}}"#,
                        );
                        update(
                            r#"{"sessionUpdate":"tool_call_update","toolCallId":"cmp","status":"completed","_meta":{"dev.muse":{"compaction":{}}}}"#,
                        );
                    } else {
                        update(
                            r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"fixture reply"}}"#,
                        );
                    }
                    reply(4, r#"{"stopReason":"end_turn"}"#);
                } else {
                    panic!("unexpected RPC");
                }
            }
        }
        _ => panic!("unexpected fixture name"),
    }
}
