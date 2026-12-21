use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{Datelike, Days, Local, NaiveDate, TimeZone};
use e_runtime::usage_stats::{Amount, Entry, Route, Scope, Session, Totals};

use crate::i18n::tr;

#[derive(Default)]
pub(crate) struct Data {
    pub session: Option<Session>,
    pub entries: Vec<Entry>,
}

#[derive(Default)]
pub(crate) struct Conversation {
    pub data: Data,
    pub totals: Totals,
    pub timing: [Amount; 3],
    pub routes: Vec<Route>,
}

impl Conversation {
    pub fn build(mut data: Data) -> Self {
        data.entries
            .sort_unstable_by_key(|entry| (entry.turn.started_ms, entry.id));
        let mut result = Self::default();
        let mut routes = BTreeMap::new();
        for entry in &data.entries {
            for group in &entry.turn.groups {
                result.totals.merge(group.totals);
                let route = &group.route;
                routes
                    .entry((route.agent.display_name(), &route.provider, &route.model))
                    .or_insert(route);
            }
            for (total, time) in result.timing.iter_mut().zip([
                entry.turn.model_ms,
                entry.turn.tool_ms,
                entry.turn.other_ms,
            ]) {
                total.observe(time);
                total.partial |= entry.turn.partial_activity;
            }
        }
        result.routes = routes.into_values().cloned().collect();
        result.data = data;
        result
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Metric {
    #[default]
    Tokens,
    Cost,
    Time,
    Calls,
}

impl Metric {
    pub const ALL: [Self; 4] = [Self::Tokens, Self::Cost, Self::Time, Self::Calls];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Tokens => tr("总 Token", "Total tokens"),
            Self::Cost => tr("已知费用", "Known cost"),
            Self::Time => tr("执行时长", "Execution time"),
            Self::Calls => tr("模型调用", "Model calls"),
        }
    }

    pub fn get(self, total: Totals) -> Amount {
        match self {
            Self::Tokens => total.token_total(),
            Self::Cost => total.cost_nanos,
            Self::Time => total.elapsed_ms,
            Self::Calls => total.calls,
        }
    }

    pub fn format(self, value: Amount) -> String {
        match value.known {
            Some(n) => format!("{}{}", self.value(n), if value.partial { "+" } else { "" }),
            None => "—".into(),
        }
    }

    pub fn value(self, n: u64) -> String {
        match self {
            Self::Cost if n > 0 && n < 100_000 => "<$0.0001".into(),
            Self::Cost if n > 0 && n < 10_000_000 => format!("${:.4}", n as f64 / 1e9),
            Self::Cost => format!("${:.2}", n as f64 / 1e9),
            Self::Time => e_runtime::format_duration_ms(n),
            _ if n >= 1_000_000 => format!("{:.2}M", n as f64 / 1e6),
            _ if n >= 1_000 => format!("{:.1}K", n as f64 / 1000.),
            _ => n.to_string(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Bucket {
    pub start: i64,
    pub label: String,
}

#[derive(Clone)]
pub(crate) struct Range {
    pub buckets: Vec<Bucket>,
    pub until: i64,
}

fn midnight(day: NaiveDate) -> i64 {
    (0..24)
        .find_map(|hour| {
            Local
                .from_local_datetime(&day.and_hms_opt(hour, 0, 0)?)
                .earliest()
        })
        .map_or_else(
            || {
                day.and_hms_opt(0, 0, 0)
                    .unwrap()
                    .and_utc()
                    .timestamp_millis()
            },
            |t| t.timestamp_millis(),
        )
}

impl Range {
    pub fn new(index: usize) -> Self {
        let today = Local::now().date_naive();
        let first = today - Days::new([0, 2, 6, 29, 364][index]);
        let until = midnight(today + Days::new(1));
        let mut buckets = Vec::new();
        for day in first.iter_days().take_while(|day| *day <= today) {
            let start = midnight(day);
            let next = midnight(day + Days::new(1));
            if index <= 1 {
                let hours = if index == 0 { 1 } else { 6 };
                for time in (start..next).step_by(hours * 3_600_000) {
                    let label = Local
                        .timestamp_millis_opt(time)
                        .single()
                        .map(|time| {
                            time.format(if index == 0 { "%H:%M" } else { "%m/%d %H:%M" })
                                .to_string()
                        })
                        .unwrap_or_default();
                    buckets.push(Bucket { start: time, label });
                }
            } else if index != 4 || day == first || day.day() == 1 {
                buckets.push(Bucket {
                    start,
                    label: day
                        .format(if index == 4 { "%Y-%m" } else { "%m/%d" })
                        .to_string(),
                });
            }
        }
        Self { buckets, until }
    }

    pub fn scope(&self) -> Scope {
        Scope::Range {
            since_ms: self.buckets[0].start,
            until_ms: self.until,
        }
    }
}

pub(crate) fn date(ms: i64, time: bool) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|date| {
            date.format(if time { "%m/%d %H:%M" } else { "%m/%d" })
                .to_string()
        })
        .unwrap_or_default()
}

pub(crate) fn project_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

pub(crate) fn model_label(route: &Route) -> &str {
    if route.model.is_empty() {
        tr("未知模型", "Unknown model")
    } else {
        &route.model
    }
}

pub(crate) type Model = (String, String);
fn model(route: &Route) -> Model {
    (route.provider.clone(), route.model.clone())
}

#[derive(Clone, Default)]
pub(crate) struct Filter {
    pub project: Option<String>,
    pub model: Option<Model>,
}

pub(crate) struct Ranked {
    pub session: Session,
    pub latest: i64,
    pub routes: Vec<Route>,
    pub totals: Totals,
    pub search: String,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SeriesKey(pub String, pub String);
impl SeriesKey {
    pub fn label(&self) -> &str {
        if self.1.is_empty() { &self.0 } else { &self.1 }
    }
}

#[derive(Default)]
pub(crate) struct Overview {
    pub ranked: Vec<Ranked>,
    order: [Vec<usize>; 8],
    pub total: Totals,
    pub projects: BTreeSet<String>,
    pub models: BTreeSet<Model>,
    pub by_agent: BTreeMap<SeriesKey, Vec<Totals>>,
    pub by_model: BTreeMap<SeriesKey, Vec<Totals>>,
}

impl Overview {
    pub fn build(data: &Data, range: &Range, filter: &Filter) -> Self {
        let mut view = Self::default();
        let mut sessions = HashMap::<_, Ranked>::new();
        for row in &data.entries {
            if row.turn.started_ms >= range.until {
                continue;
            }
            let index = range
                .buckets
                .partition_point(|bucket| bucket.start <= row.turn.started_ms);
            let Some(index) = index.checked_sub(1) else {
                continue;
            };
            view.projects.insert(row.session.project.clone());
            for group in &row.turn.groups {
                let model = model(&group.route);
                view.models.insert(model.clone());
                if filter
                    .project
                    .as_ref()
                    .is_some_and(|p| p != &row.session.project)
                    || filter.model.as_ref().is_some_and(|m| m != &model)
                {
                    continue;
                }
                let agent = group.route.agent.display_name();
                let session = sessions.entry(&row.session.id).or_insert_with(|| Ranked {
                    session: row.session.clone(),
                    latest: row.turn.started_ms,
                    routes: Vec::new(),
                    totals: Totals::default(),
                    search: row.session.title.to_lowercase(),
                });
                if row.turn.started_ms > session.latest {
                    session.latest = row.turn.started_ms;
                    session.session.clone_from(&row.session);
                }
                if !session.routes.contains(&group.route) {
                    session.routes.push(group.route.clone());
                    session
                        .search
                        .push_str(&format!(" {agent} {} {}", model.0, model.1).to_lowercase());
                }
                // A conversation may have run in more than one project.
                let project = row.session.project.to_lowercase();
                if !session.search.contains(&project) {
                    session.search.push(' ');
                    session.search.push_str(&project);
                }
                session.totals.merge(group.totals);
                view.total.merge(group.totals);
                for (key, map) in [
                    (SeriesKey(agent.into(), String::new()), &mut view.by_agent),
                    (
                        SeriesKey(
                            model.0,
                            if model.1.is_empty() {
                                "?".into()
                            } else {
                                model.1
                            },
                        ),
                        &mut view.by_model,
                    ),
                ] {
                    map.entry(key)
                        .or_insert_with(|| vec![Totals::default(); range.buckets.len()])[index]
                        .merge(group.totals);
                }
            }
        }
        view.ranked = sessions.into_values().collect();
        for metric in Metric::ALL {
            for ascending in [false, true] {
                let order = &mut view.order[metric.index() * 2 + usize::from(ascending)];
                order.extend(0..view.ranked.len());
                order.sort_unstable_by(|&a, &b| {
                    let (a, b) = (&view.ranked[a], &view.ranked[b]);
                    let left = metric.get(a.totals).known;
                    let right = metric.get(b.totals).known;
                    right
                        .is_some()
                        .cmp(&left.is_some())
                        .then_with(|| {
                            if ascending {
                                left.cmp(&right)
                            } else {
                                right.cmp(&left)
                            }
                        })
                        .then_with(|| b.latest.cmp(&a.latest))
                        .then_with(|| a.session.id.cmp(&b.session.id))
                });
            }
        }
        view
    }

    pub fn ranking(
        &self,
        metric: Metric,
        ascending: bool,
        query: &str,
    ) -> impl Iterator<Item = &Ranked> {
        let query = query.to_lowercase();
        self.order[metric.index() * 2 + usize::from(ascending)]
            .iter()
            .map(|&i| &self.ranked[i])
            .filter(move |row| {
                query
                    .split_whitespace()
                    .all(|term| row.search.contains(term))
            })
    }
}
