use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
};

fn request() -> Request {
    Request {
        utterance: "um schedule kick a doc today but do not deploy".into(),
        draft: Some("Read-only draft reference: Qikadoc checklist.".into()),
        vocabulary: "Qikadoc".into(),
        rules: "Preserve the project name's capitalization.".into(),
    }
}

fn dialogue() -> Vec<ContextMessage> {
    vec![
        ContextMessage {
            kind: ContextKind::User,
            text: "The synthetic project is named Qikadoc.".into(),
        },
        ContextMessage {
            kind: ContextKind::Assistant,
            text: "Understood: Qikadoc is the project name.".into(),
        },
    ]
}

fn response(finish: &str, content: serde_json::Value, refusal: serde_json::Value) -> String {
    json!({"choices": [{"finish_reason": finish, "message": {"content": content, "refusal": refusal}}]}).to_string()
}

#[test]
fn legacy_voice_preference_does_not_authorize_correction() -> anyhow::Result<()> {
    let voice: crate::voice::Config =
        serde_json::from_value(json!({"refine": true, "vocabulary": "Tokio"}))?;
    assert!(!voice.correction.enabled);
    assert_eq!(voice.vocabulary, "Tokio");
    Ok(())
}

#[tokio::test]
async fn deepseek_wire_and_output_safety() -> anyhow::Result<()> {
    // An independent HTTP peer checks actual requests and sends adversarial responses.
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut provider = DeepSeek::new().unwrap();
    provider.endpoint = format!("http://{}/chat/completions", listener.local_addr()?);
    let good = r#"{"text":"Schedule Qikadoc today, but do not deploy."}"#;
    let standard = (
        "um schedule kick a doc today but do not deploy",
        Some("Read-only draft reference: Qikadoc checklist."),
    );
    let correction = |utterance, draft, text, expected| {
        let content = json!({"text": text}).to_string();
        (
            (utterance, draft),
            "200 OK",
            response("stop", json!(content), json!(null)),
            expected,
        )
    };
    let cases = [
        correction(
            standard.0,
            None,
            "Schedule Qikadoc today, but do not deploy.",
            Ok("Schedule Qikadoc today, but do not deploy."),
        ),
        correction(
            "嗯",
            Some("第一步：请先检查日志！"),
            "请先检查日志。",
            Err(Error::InvalidResponse),
        ),
        correction(
            "然后重启服务",
            Some("请先检查日志。"),
            "请先检查日志，然后重启服务。",
            Err(Error::InvalidResponse),
        ),
        correction(
            "请先检查日志",
            Some("请先检查日志。"),
            "请先检查日志。",
            Ok("请先检查日志。"),
        ),
        correction(
            "restart toke yo",
            Some("Tokio"),
            "Restart Tokio.",
            Ok("Restart Tokio."),
        ),
    ];
    let invalid = [
        (
            "200 OK",
            response("length", json!(good), json!(null)),
            Err(Error::InvalidResponse),
        ),
        (
            "200 OK",
            response("content_filter", json!(good), json!(null)),
            Err(Error::InvalidResponse),
        ),
        (
            "200 OK",
            response("stop", json!(good), json!("blocked")),
            Err(Error::InvalidResponse),
        ),
        (
            "200 OK",
            response("stop", json!("not JSON"), json!(null)),
            Err(Error::InvalidResponse),
        ),
        (
            "200 OK",
            response("stop", json!(r#"{"text":" "}"#), json!(null)),
            Err(Error::InvalidResponse),
        ),
        (
            "200 OK",
            response(
                "stop",
                json!(r#"{"text":"fixture-placeholder"}"#),
                json!(null),
            ),
            Err(Error::InvalidResponse),
        ),
        (
            "200 OK",
            "x".repeat(RESPONSE_BYTES + 1),
            Err(Error::InvalidResponse),
        ),
        ("302 Found", String::new(), Err(Error::Service)),
        (
            "401 Unauthorized",
            "do not display this diagnostic".into(),
            Err(Error::CredentialsRejected),
        ),
    ];
    let cases: Vec<_> = cases
        .into_iter()
        .chain(invalid.map(|(status, output, expected)| (standard, status, output, expected)))
        .collect();
    let expected: Vec<_> = cases
        .iter()
        .map(|(input, _, _, expected)| (*input, *expected))
        .collect();
    let peer = std::thread::spawn(move || -> anyhow::Result<()> {
        listener.set_nonblocking(true)?;
        for ((utterance, draft), status, output, _) in cases {
            let until = Instant::now() + DEADLINE;
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < until =>
                    {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => return Err(error.into()),
                }
            };
            stream.set_nonblocking(false)?;
            stream.set_read_timeout(Some(DEADLINE))?;
            stream.set_write_timeout(Some(DEADLINE))?;
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line)?;
            assert_eq!(line.trim_end(), "POST /chat/completions HTTP/1.1");
            let mut length = None;
            let mut authorized = false;
            loop {
                line.clear();
                if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("content-length") {
                        length = Some(value.trim().parse()?);
                    }
                    if name.eq_ignore_ascii_case("authorization") {
                        authorized = value.trim() == "Bearer fixture-placeholder";
                    }
                }
            }
            assert!(authorized);
            let mut bytes = vec![0; length.expect("request length")];
            reader.read_exact(&mut bytes)?;
            let body: serde_json::Value = serde_json::from_slice(&bytes)?;
            assert_eq!(body["model"], "deepseek-flash");
            assert_eq!(body["thinking"]["type"], "disabled");
            assert_eq!(body["response_format"]["type"], "json_object");
            assert_eq!(body["messages"][0]["role"], "system");
            assert!(
                !body["messages"][0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("Qikadoc")
            );
            assert_eq!(body["messages"][1]["role"], "user");
            let data: serde_json::Value =
                serde_json::from_str(body["messages"][1]["content"].as_str().unwrap())?;
            assert_eq!(data["utterance"], utterance);
            if let Some(draft) = draft {
                assert_eq!(
                    data["dialogue"][0]["text"],
                    "The synthetic project is named Qikadoc."
                );
                assert_eq!(data["dialogue"][1]["speaker"], "assistant");
                assert_eq!(data["dialogue"].as_array().unwrap().len(), 2);
                assert_eq!(data["draft"], draft);
            } else {
                assert!(data.get("draft").is_none() && data.get("dialogue").is_none());
            }
            assert_eq!(data["vocabulary"], "Qikadoc");
            assert_eq!(data["rules"], "Preserve the project name's capitalization.");
            let location = if status.starts_with("302") {
                "Location: /unexpected-retry\r\n"
            } else {
                ""
            };
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status}\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n{output}",
                output.len()
            )?;
        }
        Ok(())
    });
    let mut lines = dialogue();
    lines.push(ContextMessage {
        kind: ContextKind::ToolSummary,
        text: "tool data must not leave".into(),
    });
    let mut results = Vec::new();
    for &((utterance, draft), _) in &expected {
        let request = Request {
            utterance: utterance.into(),
            draft: draft.map(str::to_owned),
            ..request()
        };
        let lines = if draft.is_none() {
            Vec::new()
        } else {
            lines
                .iter()
                .map(|message| ContextMessage {
                    kind: message.kind,
                    text: message.text.clone(),
                })
                .collect()
        };
        results.push(
            provider
                .correct(request, lines, "fixture-placeholder")
                .await,
        );
    }
    peer.join().expect("loopback request verification")?;
    for (actual, ((utterance, _), expected)) in results.iter().zip(expected) {
        assert_eq!(actual.as_deref().map_err(|e| *e), expected, "{utterance}");
    }
    Ok(())
}

// Opt-in: reads only the explicitly supplied process variable, never the OS credential store.
#[tokio::test]
#[ignore = "requires an authorized temporary DEEPSEEK_API_KEY and sends synthetic dialogue to the official API"]
async fn deepseek_live_synthetic() {
    let key = std::env::var(credentials::ENV)
        .expect("supply DEEPSEEK_API_KEY in the test process environment");
    let deadline = Instant::now() + DEADLINE;
    let provider = DeepSeek::new().expect("DeepSeek client unavailable");
    let (reply, result) = bounded(1);
    let mut request = request();
    // Recover the spelling from dialogue, not from the draft or vocabulary.
    request.draft = Some("Read-only draft. Do not include this text in the correction.".into());
    request.vocabulary.clear();
    request.rules.clear();
    bounded_reply(reply, deadline, provider.correct(request, dialogue(), &key)).await;
    let edited = result
        .recv()
        .await
        .expect("correction worker closed")
        .expect("DeepSeek correction failed");
    let lowercase = edited.to_lowercase();
    assert!(
        edited.contains("Qikadoc")
            && lowercase.contains("today")
            && (lowercase.contains("do not deploy") || lowercase.contains("don't deploy"))
            && !lowercase.contains("read-only draft"),
        "correction did not preserve the synthetic project name, timing and negation"
    );
}
