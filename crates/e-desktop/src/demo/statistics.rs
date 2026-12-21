use chrono::{Days, Local, TimeZone};
use e_runtime::{
    BackendId as B, agent::timeline::TokenUsage, shared_session::ToolStatus, usage_stats::*,
};

use crate::{i18n::tr, statistics::Data};

use super::Demo;

pub(super) fn sample(demo: &Demo, scope: Scope) -> Data {
    let session = |r: &super::Fixture| Session {
        id: r.info.id.clone(),
        title: r.info.title.clone(),
        project: r.info.cwd.to_string_lossy().into(),
    };
    let mut result = Data::default();
    if let Scope::Conversation(id) = &scope {
        result.session = demo.rows.iter().find(|r| &r.info.id == id).map(session);
    }
    if !demo.bundled_usage {
        return result;
    }
    let today = Local::now().date_naive();
    let cases = [
        (B::Codex, "openai", "GPT-5.4"),
        (B::Claude, "anthropic", "Claude Sonnet 4.6"),
        (B::Pi, "google", "Gemini 3 Pro"),
        (B::Pi, "openai", "GPT-5 mini"),
        (B::Claude, "anthropic", "Claude Haiku 4.5"),
        (B::Pi, "google", "Gemini 3 Flash"),
    ];
    let prompts = [
        tr(
            "分析现有实现，找出需要调整的模块。",
            "Inspect the current implementation.",
        ),
        tr(
            "按方案实现，保持现有接口。",
            "Implement the proposal without changing the interface.",
        ),
        tr(
            "运行相关测试，确认没有回归。",
            "Run the relevant tests and check for regressions.",
        ),
        tr(
            "处理边界情况，再检查改动。",
            "Handle edge cases and review the changes.",
        ),
        tr(
            "总结改动和验证结果。",
            "Summarize the implementation and verification.",
        ),
    ];
    for (index, row) in demo.rows.iter().enumerate() {
        let session = session(row);
        for (round, prompt) in prompts.iter().enumerate() {
            let days = match round {
                0 => 90 + index * 17,
                1 => 19 + index % 5,
                _ => index % 5 + (4 - round),
            };
            let day = today - Days::new(days as u64);
            let start = day
                .and_hms_opt((8 + index * 2 % 15) as u32, (13 + round * 7) as u32, 0)
                .unwrap();
            let Some(start) = Local.from_local_datetime(&start).earliest() else {
                continue;
            };
            let started_ms = start
                .timestamp_millis()
                .min(Local::now().timestamp_millis() - 60_000);
            if !match &scope {
                Scope::Range { since_ms, until_ms } => (*since_ms..*until_ms).contains(&started_ms),
                Scope::Conversation(id) => id == &session.id,
            } {
                continue;
            }
            let (agent, provider, model) = cases[(index + round / 3) % cases.len()];
            let route = Route {
                agent,
                provider: provider.into(),
                model: model.into(),
            };
            let wave = ((index * 31 + round * 23) % 135) as u64;
            let response = 10_000 + (wave % 35) * 950;
            let search = 1_600 + (wave % 9) * 400;
            let verify = 4_600 + (wave % 19) * 450;
            let mut calls = Vec::new();
            let mut totals = Totals::default();
            let mut at = 0;
            for call in 0..3 {
                let duration = response / (call + 1);
                let tokens = TokenUsage {
                    input_tokens: 950 + wave * 70,
                    output_tokens: 320 + wave * 8,
                    cache_read_tokens: 1800 + wave * 940 / (call + 1),
                    cache_write_tokens: call * 650,
                };
                let cost =
                    (!wave.is_multiple_of(7)).then_some(4_000_000 + wave * 560_000 / (call + 1));
                totals.observe_model_call(Some(tokens), cost);
                calls.push(Call {
                    kind: CallKind::Model {
                        route: route.clone(),
                        tokens: Some(tokens),
                        cost_nanos: cost,
                    },
                    interval: Some([at, at + duration]),
                    outcome: ToolStatus::Completed,
                });
                at += duration;
                if call == 0 {
                    calls.push(tool("Read", at, at + search / 2, true));
                    calls.push(tool("Search", at, at + search, true));
                    at += search;
                }
                if call == 1 {
                    calls.push(tool("Command", at, at + verify, !wave.is_multiple_of(11)));
                    at += verify;
                }
            }
            totals.elapsed_ms.observe(Some(at));
            result.entries.push(Entry {
                id: (index * prompts.len() + round + 1) as i64,
                session: session.clone(),
                turn: Turn {
                    started_ms,
                    groups: vec![Group { route, totals }],
                    model_ms: Some(at - search - verify),
                    tool_ms: Some(search + verify),
                    other_ms: Some(0),
                    partial_activity: false,
                },
                detail: matches!(scope, Scope::Conversation(_)).then(|| Detail {
                    excerpt: Some((*prompt).into()),
                    calls,
                }),
            });
        }
    }
    result
        .entries
        .sort_by_key(|entry| (entry.turn.started_ms, entry.id));
    result
}

fn tool(name: &str, from: u64, to: u64, ok: bool) -> Call {
    Call {
        kind: CallKind::Tool { name: name.into() },
        interval: Some([from, to]),
        outcome: if ok {
            ToolStatus::Completed
        } else {
            ToolStatus::Failed
        },
    }
}
