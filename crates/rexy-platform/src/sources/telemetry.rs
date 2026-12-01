use super::{ConnectionKind, HttpSimulation, Query, Scope, Signal};
use crate::Result;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fmt::Write as _, sync::Arc};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Observation {
    pub reference: String,
    pub connector: String,
    pub observed_at: i64,
    pub value: Measurement,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Measurement {
    Requests {
        requests: u32,
        failed: u32,
        baseline_requests: u32,
        baseline_failed: u32,
        p95_ms: u32,
        baseline_p95_ms: u32,
    },
    Logs {
        code: String,
        count: u32,
        dependency: String,
        entry: String,
    },
    Trend {
        previous_p95_ms: u32,
        current_p95_ms: u32,
    },
    Incident {
        code: String,
        occurrences: u32,
        route: String,
    },
    Change {
        version: String,
        description: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Sample {
    pub service: String,
    pub environment: String,
    pub window_end: i64,
    pub records: Vec<Observation>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Evidence {
    pub reference: String,
    pub connection: String,
    pub kind: ConnectionKind,
    pub connector: String,
    pub observed_at: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub caption: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    pub value: Measurement,
}

pub(super) trait TelemetryReader: Send + Sync {
    fn scope(&self) -> Result<Scope>;
    fn read(&self, service: &str, environment: &str) -> Result<Sample>;
}

#[derive(Clone)]
pub struct TelemetrySources(Vec<Connection>);

struct Connection {
    id: String,
    kind: ConnectionKind,
    reader: Arc<dyn TelemetryReader>,
}

impl Clone for Connection {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            kind: self.kind,
            reader: Arc::clone(&self.reader),
        }
    }
}

impl TelemetrySources {
    pub(super) fn simulation(reader: HttpSimulation) -> Self {
        Self(vec![Connection {
            id: "workplace-simulation".into(),
            kind: ConnectionKind::Simulation,
            reader: Arc::new(reader),
        }])
    }

    pub fn scope(&self) -> Result<Scope> {
        let scopes = self.scopes()?;
        let team = scopes
            .first()
            .ok_or("No telemetry connection")?
            .team
            .clone();
        let mut services = BTreeSet::new();
        for scope in scopes.into_iter().filter(|scope| scope.team == team) {
            services.extend(scope.services);
        }
        Ok(Scope {
            team,
            services: services.into_iter().collect(),
        })
    }

    pub fn signal(&self, team: &str, service: &str, environment: &str) -> Result<Signal> {
        let mut evidence = Vec::new();
        let mut identities = BTreeSet::new();
        let mut ends = Vec::new();
        let mut complete = true;
        let mut recovered = true;
        for (connection, scope) in self.0.iter().zip(self.scopes()?) {
            if scope.team != team || !scope.services.iter().any(|entry| entry == service) {
                continue;
            }
            let sample = connection.reader.read(service, environment)?;
            if sample.service != service || sample.environment != environment {
                return Err("Source does not match the investigation scope".into());
            }
            ends.push(sample.window_end);
            let mut metric = false;
            for record in sample.records {
                if !identities.insert(record.reference.clone()) {
                    return Err("Telemetry connections returned the same evidence reference".into());
                }
                if let Some(elevated) = record.value.elevated(environment) {
                    metric = true;
                    recovered &= !elevated;
                }
                let (caption, detail) = record.value.describe();
                evidence.push(Evidence {
                    reference: record.reference,
                    connection: connection.id.clone(),
                    kind: connection.kind,
                    connector: record.connector,
                    observed_at: record.observed_at,
                    caption: caption.into(),
                    detail,
                    value: record.value,
                });
            }
            complete &= metric;
        }
        if ends.is_empty() {
            return Err("No telemetry connection covers this service".into());
        }
        let revision = crate::digest(&serde_json::to_vec(&(
            service,
            environment,
            &ends,
            &evidence,
        ))?);
        let incident = (!recovered && complete)
            .then(|| {
                let groups: Vec<_> = evidence
                    .iter()
                    .filter_map(|record| {
                        if let Measurement::Logs {
                            code,
                            dependency,
                            count,
                            ..
                        } = &record.value
                        {
                            if *count > 0 {
                                return Some((&record.connection, code, dependency));
                            }
                        }
                        None
                    })
                    .collect();
                serde_json::to_vec(&(team, service, environment, groups))
                    .map(|value| crate::digest(&value))
            })
            .transpose()?;
        let mut signal = Signal {
            service: service.into(),
            environment: environment.into(),
            revision,
            incident,
            fresh: complete,
            recovered: complete && recovered,
            summary: String::new(),
            references: Vec::new(),
            evidence,
        };
        signal.describe();
        Ok(signal)
    }

    fn scopes(&self) -> Result<Vec<Scope>> {
        self.0
            .iter()
            .map(|connection| connection.reader.scope())
            .collect()
    }
}

impl Signal {
    /// Keep the tool response within the model's record allowance. Display fields are derived
    /// again from the same observation when the host projects the report.
    pub fn compact(&mut self) {
        self.summary.clear();
        self.references.clear();
        for record in &mut self.evidence {
            record.caption.clear();
            record.detail.clear();
        }
    }

    pub fn describe(&mut self) {
        if self.evidence.is_empty() {
            return;
        }
        for record in &mut self.evidence {
            let (caption, detail) = record.value.describe();
            record.caption = caption.into();
            record.detail = detail;
        }
        let metric = |record: &&Evidence| record.value.elevated(&self.environment).is_some();
        let elevated = |record: &&Evidence| record.value.elevated(&self.environment) == Some(true);
        self.summary = self
            .evidence
            .iter()
            .find(elevated)
            .or_else(|| self.evidence.iter().find(metric))
            .map_or_else(
                || "No valid request measurements were returned.".into(),
                |record| record.detail.clone(),
            );
        if !self.recovered {
            if let Some(log) = self.evidence.iter().find(
                |record| matches!(&record.value, Measurement::Logs { count, .. } if *count > 0),
            ) {
                let _ = write!(self.summary, " {}", log.detail);
            }
        }
        self.references = self
            .evidence
            .iter()
            .map(|record| record.reference.clone())
            .collect();
    }
}

impl Measurement {
    fn elevated(&self, environment: &str) -> Option<bool> {
        let Self::Requests {
            requests,
            failed,
            baseline_requests,
            baseline_failed,
            p95_ms,
            baseline_p95_ms,
        } = self
        else {
            return None;
        };
        if *requests == 0
            || *baseline_requests == 0
            || failed > requests
            || baseline_failed > baseline_requests
            || *baseline_p95_ms == 0
        {
            return None;
        }
        let rate = u64::from(*failed) * u64::from(*baseline_requests);
        let baseline = u64::from(*baseline_failed) * u64::from(*requests);
        Some(if environment == "production" {
            *failed >= 5 && rate / 2 > baseline
        } else {
            u64::from(*p95_ms) * 2 > u64::from(*baseline_p95_ms) * 3
        })
    }

    fn describe(&self) -> (&'static str, String) {
        match self {
            Self::Requests { requests, failed, baseline_requests, baseline_failed, p95_ms, baseline_p95_ms } => (
                "Request metrics", format!("In 15 minutes, {failed} of {requests} requests failed. The baseline was {baseline_failed} of {baseline_requests}. The 95th-percentile latency was {p95_ms} ms versus {baseline_p95_ms} ms.")
            ),
            Self::Logs { code, count, dependency, entry } => (
                "Application logs", format!("{count} entries with {code} for {dependency}. Sample: {entry}")
            ),
            Self::Trend { previous_p95_ms, current_p95_ms } => (
                "Latency trend", format!("The 95th-percentile latency moved from {previous_p95_ms} ms to {current_p95_ms} ms across adjacent windows.")
            ),
            Self::Incident { code, occurrences, route } => (
                "Error group", format!("{occurrences} occurrences of {code} on {route} in this window.")
            ),
            Self::Change { version, description } => (
                "Release activity", format!("{version} — {description}")
            ),
        }
    }
}

impl TelemetryReader for HttpSimulation {
    fn scope(&self) -> Result<Scope> {
        self.read(&Query::Scope)
    }

    fn read(&self, service: &str, environment: &str) -> Result<Sample> {
        self.read(&Query::Telemetry {
            service: service.into(),
            environment: environment.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Adapter {
        team: &'static str,
        reference: &'static str,
        failed: u32,
    }

    impl TelemetryReader for Adapter {
        fn scope(&self) -> Result<Scope> {
            Ok(Scope {
                team: self.team.into(),
                services: vec!["gateway".into()],
            })
        }

        fn read(&self, service: &str, environment: &str) -> Result<Sample> {
            Ok(Sample {
                service: service.into(),
                environment: environment.into(),
                window_end: 60_000,
                records: vec![Observation {
                    reference: self.reference.into(),
                    connector: "Requests".into(),
                    observed_at: 60_000,
                    value: Measurement::Requests {
                        requests: 1_000,
                        failed: self.failed,
                        baseline_requests: 1_000,
                        baseline_failed: 1,
                        p95_ms: 420,
                        baseline_p95_ms: 200,
                    },
                }],
            })
        }
    }

    #[test]
    fn telemetry_composes_same_kind_accounts_with_provenance_and_scope() -> Result<()> {
        let adapter = |id, team, reference, failed, kind| Connection {
            id: String::from(id),
            kind,
            reader: Arc::new(Adapter {
                team,
                reference,
                failed,
            }),
        };
        let sources = TelemetrySources(vec![
            adapter(
                "east",
                "Core",
                "https://east.example.test/metric",
                12,
                ConnectionKind::Connected,
            ),
            adapter(
                "simulation",
                "Core",
                "mock://metrics/west",
                2,
                ConnectionKind::Simulation,
            ),
            adapter(
                "other-team",
                "Design",
                "https://design.example.test/metric",
                19,
                ConnectionKind::Connected,
            ),
        ]);
        let signal = sources.signal("Core", "gateway", "production")?;
        assert!(signal.fresh && !signal.recovered);
        assert_eq!(signal.evidence.len(), 2);
        assert_eq!(signal.evidence[0].connection, "east");
        assert_eq!(signal.evidence[1].kind, ConnectionKind::Simulation);
        assert!(sources.signal("Core", "search", "production").is_err());
        Ok(())
    }
}
