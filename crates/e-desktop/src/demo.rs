use crate::port::*;
use e_runtime::{BackendId, shared_session::Route};
use serde::Deserialize;
use std::{collections::HashMap, time::Duration};

#[derive(Deserialize)]
struct Fixture {
    #[serde(flatten)]
    info: Session,
    #[serde(default)]
    items: Vec<Item>,
    #[serde(default)]
    status: Status,
}

struct Demo {
    rows: Vec<Fixture>,
    active: HashMap<Key, usize>,
    pending: HashMap<usize, usize>,
}

pub fn start(source: &str) -> anyhow::Result<(Commands, Events, HashMap<String, Status>)> {
    let rows: Vec<Fixture> = serde_json::from_str(source)?;
    let status: HashMap<_, _> = rows.iter().map(|r| (r.info.id.clone(), r.status)).collect();
    anyhow::ensure!(
        status.len() == rows.len() && !status.contains_key(""),
        "模拟会话 id 必须唯一且不能为空"
    );
    let (tx, rx) = async_channel::bounded(64);
    let (out, events) = async_channel::bounded(128);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    std::thread::Builder::new()
        .name("desktop-fixture".into())
        .spawn(move || {
            let mut demo = Demo {
                rows,
                active: HashMap::new(),
                pending: HashMap::new(),
            };
            runtime.block_on(async move {
                let mut timer = tokio::time::interval(Duration::from_millis(330));
                timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    let batch = tokio::select! {
                        cmd = rx.recv() => match cmd {
                            Err(_) => break,
                            Ok(cmd)=>demo.command(cmd),
                        },
                        _ = timer.tick(), if !demo.pending.is_empty() => demo.advance(),
                    };
                    for event in batch {
                        if out.send(event).await.is_err() {
                            return;
                        }
                    }
                }
            });
        })?;
    Ok((tx, events, status))
}

impl Demo {
    fn command(&mut self, command: Command) -> Vec<Event> {
        let mut batch = Vec::new();
        match command {
            Command::List => {
                let mut models = Vec::new();
                let defaults =
                    [BackendId::Pi, BackendId::Codex, BackendId::Antigravity].map(|backend| {
                        Route {
                            backend,
                            model: None,
                        }
                    });
                for route in self
                    .rows
                    .iter()
                    .map(|r| r.info.route.clone())
                    .chain(defaults)
                {
                    if !models.contains(&route) {
                        models.push(route);
                    }
                }
                let efforts = models
                    .iter()
                    .filter(|r| r.model.is_some())
                    .map(|r| {
                        (
                            r.clone(),
                            ["low", "medium", "high", "xhigh"]
                                .map(str::to_owned)
                                .to_vec(),
                        )
                    })
                    .collect();
                batch.push(Event::Models(models));
                batch.push(Event::Efforts(efforts));
                batch.push(Event::Sessions(
                    self.rows.iter().map(|r| r.info.clone()).collect(),
                ));
            }
            Command::Attach {
                key,
                cwd,
                route,
                existing,
            } => {
                let i = if let Some(id) = existing {
                    let Some(index) = self.rows.iter().position(|r| r.info.id == id) else {
                        return vec![Event::Disconnected(key, "未找到此模拟会话".into())];
                    };
                    index
                } else {
                    let mut id = format!("debug-{key}");
                    while self.rows.iter().any(|r| r.info.id == id) {
                        id.push('_');
                    }
                    self.rows.push(Fixture {
                        info: Session {
                            id,
                            cwd,
                            title: "新会话".into(),
                            route,
                        },
                        items: vec![],
                        status: Status::Idle,
                    });
                    self.rows.len() - 1
                };
                let r = &self.rows[i];
                self.active.insert(key, i);
                batch.extend([
                    Event::Attached(key, r.info.clone()),
                    Event::Control(key, true),
                    Event::Transcript(key, r.items.clone(), false, TranscriptOrigin::History),
                    Event::State(key, r.status),
                ]);
                if r.status == Status::Blocked {
                    batch.push(Event::Decision(
                        key,
                        Some((1, "模拟确认：保留键盘焦点所在面板的滚动位置吗？".into())),
                    ));
                }
            }
            Command::Detach(key) => {
                self.active.remove(&key);
            }
            Command::Send(key, text, route) => {
                let Some(&i) = self.active.get(&key) else {
                    return batch;
                };
                let r = &mut self.rows[i];
                if matches!(r.status, Status::Working | Status::Blocked) {
                    batch.push(Event::Rejected(key, text, "请等待当前操作完成".into()));
                } else {
                    r.info.route = route;
                    r.status = Status::Working;
                    r.items
                        .extend([Item::User(text), Item::Answer(String::new())]);
                    self.pending.insert(i, 0);
                    batch.extend([
                        Event::Accepted(key),
                        Event::Transcript(key, r.items.clone(), false, TranscriptOrigin::Live),
                        Event::State(key, r.status),
                    ]);
                }
            }
            Command::Interrupt(key) | Command::Decide(key, _, _) => {
                let Some(&i) = self.active.get(&key) else {
                    return batch;
                };
                self.pending.remove(&i);
                self.rows[i].status = Status::Idle;
                batch.extend([Event::State(key, Status::Idle), Event::Decision(key, None)]);
            }
            Command::Older(_) | Command::TakeControl(_) => {}
        }
        batch
    }
    fn advance(&mut self) -> Vec<Event> {
        let parts = [
            "已收到。",
            "这是模拟回复，",
            "可用于检查流式显示、",
            "切换会话和后台完成提示。",
        ];
        let mut batch = Vec::new();
        self.pending.retain(|i, step| {
            let r = &mut self.rows[*i];
            if let Some(Item::Answer(answer)) = r.items.last_mut() {
                answer.push_str(parts[*step]);
            }
            *step += 1;
            let done = *step == parts.len();
            if done {
                r.status = Status::Idle;
            }
            for (&key, _) in self.active.iter().filter(|(_, idx)| **idx == *i) {
                batch.push(Event::Transcript(
                    key,
                    r.items.clone(),
                    false,
                    TranscriptOrigin::Live,
                ));
                if done {
                    batch.push(Event::State(key, Status::Idle));
                }
            }
            !done
        });
        batch
    }
}
