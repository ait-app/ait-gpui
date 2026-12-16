//! Token reports include coverage. Account limits use a separate API and
//! may belong to a different account for every live session.
use super::*;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Group {
    #[default]
    Provider,
    Model,
    Day,
    Source,
    Outcome,
}

impl Group {
    fn dimensions(self) -> &'static [&'static str] {
        match self {
            Self::Provider => &["provider"],
            Self::Model => &["provider", "model"],
            Self::Day => &["day"],
            Self::Source => &["source"],
            Self::Outcome => &["outcome"],
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UsageRow {
    key: Value,
    pub calls: u64,
    pub failed_calls: u64,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reported_cost_usd: f64,
    pub cost_reported_requests: u64,
    pub lower_bound_calls: u64,
    pub missing_calls: u64,
}

impl UsageRow {
    pub fn name(&self, group: Group, unknown: &str) -> String {
        let field = |name: &str| {
            self.key[name]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(unknown)
        };
        match group {
            Group::Provider => provider_label(field("provider")).into(),
            Group::Model => format!("{} · {}", provider_label(field("provider")), field("model")),
            Group::Day => field("day").into(),
            Group::Source => field("source").into(),
            Group::Outcome => field("outcome").into(),
        }
    }

    pub fn tokens(&self, n: u64, short: bool) -> String {
        if self.calls > 0 && self.missing_calls >= self.calls && n == 0 {
            return "—".to_owned();
        }
        // A rounded-up value would overstate a lower bound.
        let amount = if !short || n < 1000 {
            n.to_string()
        } else {
            let (unit, suffix) = match n {
                0..1_000_000 => (1_000, "K"),
                1_000_000..1_000_000_000 => (1_000_000, "M"),
                _ => (1_000_000_000, "B"),
            };
            format!("{}.{}{suffix}", n / unit, n / (unit / 10) % 10)
        };
        if self.missing_calls > 0 || self.lower_bound_calls > 0 {
            format!("≥{amount}")
        } else {
            amount
        }
    }

    pub fn cost(&self, short: bool) -> String {
        if self.cost_reported_requests == 0 {
            return "—".into();
        }
        let amount = self.reported_cost_usd;
        if short {
            let partial = if self.cost_reported_requests < self.requests {
                "*"
            } else {
                ""
            };
            if amount > 0. && amount < 0.001 {
                format!("<$0.001{partial}")
            } else {
                format!("${amount:.3}{partial}")
            }
        } else {
            format!("${amount}")
        }
    }
}

#[derive(Default, Deserialize)]
struct Report {
    since: Option<i64>,
    rows: Vec<UsageRow>,
}

pub struct Ledger {
    pub days: u16,
    pub group: Group,
    pub error: Option<String>,
    pending: Option<Uuid>,
    start: i64,
    report: Report,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            days: 7,
            group: Group::Provider,
            error: None,
            pending: None,
            start: 0,
            report: Report::default(),
        }
    }
}

impl Ledger {
    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }
    pub fn rows(&self) -> &[UsageRow] {
        &self.report.rows
    }

    pub fn coverage_start(&self) -> Option<i64> {
        self.report.since.filter(|&t| t > self.start)
    }

    pub fn begin(&mut self, now: i64) -> (Uuid, Value) {
        let token = Uuid::new_v4();
        self.start = now.saturating_sub(i64::from(self.days) * 86_400_000);
        self.report = Report::default();
        self.error = None;
        self.pending = Some(token);
        (
            token,
            json!({"from":self.start,"to":now,"groupBy":self.group.dimensions()}),
        )
    }

    pub fn finish(&mut self, token: Uuid, result: Result<Value, String>) {
        if self.pending != Some(token) {
            return;
        }
        self.pending = None;
        match result.and_then(|data| {
            serde_json::from_value::<Report>(data)
                .map_err(|_| "The host returned an unreadable usage report.".to_owned())
        }) {
            Err(e) => self.error = Some(e),
            Ok(mut report) => {
                if self.group == Group::Day {
                    report
                        .rows
                        .sort_by(|a, b| b.key["day"].as_str().cmp(&a.key["day"].as_str()));
                } else {
                    report
                        .rows
                        .sort_by_key(|entry| std::cmp::Reverse(entry.calls));
                }
                self.report = report;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_ledger_cannot_replace_a_newer_result_even_for_the_same_group() {
        let mut l = Ledger {
            group: Group::Day,
            ..Default::default()
        };
        let (old, _) = l.begin(1_720_000_000_000);
        let (id, request) = l.begin(1_720_000_000_010);
        assert_eq!(request["groupBy"], json!(["day"]));
        assert_eq!(
            request["to"].as_i64().unwrap() - request["from"].as_i64().unwrap(),
            604_800_000
        );
        l.finish(old, Err("offline".into()));
        assert!(l.loading() && l.error.is_none());
        l.finish(
            id,
            Ok(json!({"since":1_719_999_999_998_i64,"rows":[
                {"key":{"day":"2024-07-01"},"calls":2},{"key":{"day":"2024-07-03"},"calls":1}
            ]})),
        );
        assert!(!l.loading());
        assert_eq!(l.rows()[0].name(Group::Day, "?"), "2024-07-03");
        assert_eq!(l.coverage_start(), Some(1_719_999_999_998));
        l.finish(old, Ok(json!({"rows":[]})));
        assert_eq!(l.rows().len(), 2);
    }

    #[test]
    fn zero_unknown_and_incomplete_totals_remain_distinct() {
        let mut row = UsageRow {
            calls: 2,
            requests: 3,
            ..Default::default()
        };
        assert_eq!(row.tokens(0, true), "0");
        assert_eq!(row.cost(true), "—");
        row.missing_calls = 2;
        assert_eq!(row.tokens(0, true), "—");
        row.missing_calls = 1;
        assert_eq!(row.tokens(2099, true), "≥2.0K");
        assert_eq!(row.tokens(2000, false), "≥2000");
        row.reported_cost_usd = 0.00001;
        row.cost_reported_requests = 1;
        assert_eq!(row.cost(true), "<$0.001*");
        row.cost_reported_requests = 3;
        row.reported_cost_usd = 0.;
        assert_eq!(row.cost(true), "$0.000");
    }
}
