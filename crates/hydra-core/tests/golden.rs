//! The Rust port against answers recorded from tg-gateway (scripts/golden.mjs).
use axum::http::{HeaderMap, HeaderName, HeaderValue};
use hydra_core::clients::{detect_agent, detect_client, detect_session};
use hydra_core::context::*;
use hydra_core::format::Formatter;
use hydra_core::live::LiveOutput;
use hydra_core::protocol::*;
use hydra_core::settings::Settings;
use hydra_core::upstream_stream::{Completion, WireEvent};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn golden() -> Value {
    serde_json::from_str(include_str!("fixtures/golden.json")).unwrap()
}
fn mode(v: &Value) -> ApiMode {
    if v == "openai" {
        ApiMode::OpenAi
    } else {
        ApiMode::Anthropic
    }
}
fn headers(v: &Value) -> HeaderMap {
    v.as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| {
            (
                HeaderName::try_from(k).unwrap(),
                HeaderValue::try_from(v.as_str().unwrap()).unwrap(),
            )
        })
        .collect()
}
fn golden_settings() -> Settings {
    Settings {
        models: vec!["claude-sonnet-4.5".into(), "claude-haiku-4.5".into()],
        ..Settings::default()
    }
}
fn conversation(body: &Value) -> Conversation {
    prepare(body, ApiMode::Anthropic, &golden_settings())
        .unwrap()
        .conversation
}

#[test]
fn requests_become_the_same_kiro_payload() {
    for case in golden()["prepare"].as_array().unwrap() {
        let name = &case["name"];
        let mut settings = serde_json::to_value(golden_settings()).unwrap();
        for (k, v) in case["over"].as_object().unwrap() {
            settings[k] = v.clone();
        }
        let settings = Settings::validate(settings).unwrap();
        match (prepare(&case["body"], mode(&case["mode"]), &settings), case.get("ok")) {
            (Ok(p), Some(want)) => {
                let mut payload = p.payload.clone();
                payload["conversationState"]
                    .as_object_mut()
                    .unwrap()
                    .shift_remove("conversationId");
                let names: BTreeMap<_, _> = p.tool_names.iter().collect();
                let got = json!({ "model": p.model, "stream": p.stream, "includeUsage": p.include_usage, "ignored": p.ignored,
                    "maxTokens": p.max_tokens, "stopSequences": p.stop_sequences, "toolNames": names,
                    "toolSizes": p.tool_sizes, "payload": payload, "estimatedInput": p.estimated_input });
                assert_eq!(&got, want, "{name}");
                // Byte for byte: hashes and token estimates depend on key order.
                assert_eq!(payload.to_string(), want["payload"].to_string(), "{name}: key order");
            }
            (Err(e), None) => {
                assert_eq!(json!(e.status), case["error"]["status"], "{name}");
                assert_eq!(json!(e.code), case["error"]["code"], "{name}");
            }
            (got, want) => panic!("{name}: got {:?}, want ok={}", got.map(|p| p.payload), want.is_some()),
        }
    }
}

#[test]
fn context_trimming_matches() {
    for case in golden()["context"].as_array().unwrap() {
        let c = conversation(&case["body"]);
        assert_eq!(json!(conversation_tokens(&c)), case["tokens"]);
        assert_eq!(json!(history_tokens(&c.turns)), case["history"]);
        assert_eq!(serde_json::to_value(context_breakdown(&c)).unwrap(), case["breakdown"]);
        assert_eq!(json!(prefix_hashes(&c.turns)), case["hashes"]);
        assert_eq!(json!(thread_key(Some("subagent"), &c)), case["thread"]);
        assert_eq!(
            json!(response_key(&build_payload(&c), &["x".into()])),
            case["responseKey"]
        );
        assert_eq!(json!(render_transcript(&c.turns, "OLD")), case["transcript"]);
        for clear in case["clear"].as_array().unwrap() {
            let mut c = c.clone();
            let options = serde_json::from_value(clear["options"].clone()).unwrap();
            let (cleared, saved) = clear_tool_results(&mut c, options);
            assert_eq!(json!(cleared), clear["cleared"]);
            assert_eq!(json!(saved), clear["savedTokens"]);
            assert_eq!(json!(c.turns), clear["turns"]);
        }
        for cut in case["cuts"].as_array().unwrap() {
            let from = cut["from"].as_u64().unwrap() as usize;
            let got = choose_cut(&c.turns, cut["keep"].as_f64().unwrap() as i64, from);
            let want = cut["cut"].as_u64().unwrap() as usize;
            // tg-gateway gives up when no user message can start the tail; the port goes on.
            if want > from {
                assert_eq!(got, want);
            } else {
                assert!(got == from || can_start_tail(&c.turns[got]));
            }
        }
        if case["summary"].is_array() {
            let cut = case["cuts"][0]["cut"].as_u64().unwrap() as usize;
            assert_eq!(json!(apply_summary(&c.turns, cut, "SUMMARY")), case["summary"]);
        }
    }
    assert_eq!(json!(summary_request("T")), golden()["summaryRequest"]);
}

#[test]
fn names_and_models_match() {
    let g = golden();
    for pair in g["names"].as_array().unwrap() {
        assert_eq!(json!(kiro_tool_name(pair[0].as_str().unwrap())), pair[1]);
    }
    for pair in g["models"].as_array().unwrap() {
        assert_eq!(json!(model_id(pair[0].as_str().unwrap())), pair[1]);
    }
    // tg-gateway makes a 72-character name here, which Kiro would reject.
    assert!(kiro_tool_name(&format!("{}.", "x".repeat(63))).len() <= 64);
}

#[test]
fn answers_are_streamed_the_same() {
    for flow in golden()["flows"].as_array().unwrap() {
        let name = format!("{} {}", flow["name"], flow["mode"]);
        let mut r = Completion::new(77);
        r.tool_names.insert("my_tool".into(), "my.tool".into());
        if flow["name"] == "stop" || flow["name"] == "held" {
            r.stop_sequences = vec!["</b>".into()];
        }
        let mut f = Formatter::new(mode(&flow["mode"]), "id_1", "m");
        f.created = 5;
        let mut sse = f.start(77);
        for e in flow["events"].as_array().unwrap() {
            let event = WireEvent {
                headers: serde_json::from_value(e["headers"].clone()).unwrap(),
                data: e["data"].clone(),
            };
            let d = r.accept(&event).unwrap();
            sse += &d.text.map(|t| f.text(&t)).unwrap_or_default();
            // The recorded answers carry a tool call whole, as answers from the cache still do.
            if d.tool.is_some_and(|t| t.done) {
                sse += &f.tool(r.tools.last().unwrap());
            }
        }
        sse += &r.flush().map(|t| f.text(&t)).unwrap_or_default();
        r.validate_end().unwrap();
        sse += &f.finish(&r, true);
        assert_eq!(json!(sse), flow["sse"], "{name}");
        assert_eq!(f.json(&r), flow["json"], "{name}");
        let mut live = LiveOutput::default();
        let all: Vec<char> = sse.chars().collect();
        for part in all.chunks(37) {
            live.append(&part.iter().collect::<String>());
        }
        assert_eq!(json!(live.since(0).text), flow["live"]["text"], "{name}");
    }
}

#[test]
fn clients_agents_and_sessions_match() {
    let g = golden();
    for c in g["clients"].as_array().unwrap() {
        assert_eq!(
            json!(detect_client(&headers(&c["headers"]))),
            c["client"],
            "{}",
            c["headers"]
        );
    }
    for a in g["agents"].as_array().unwrap() {
        assert_eq!(
            json!(detect_agent(&HeaderMap::new(), &a["body"])),
            a["agent"],
            "{}",
            a["body"]
        );
    }
    for s in g["sessions"].as_array().unwrap() {
        assert_eq!(
            json!(detect_session(&headers(&s["headers"]), &s["body"])),
            s["session"],
            "{s}"
        );
    }
}
