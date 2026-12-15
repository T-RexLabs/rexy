use super::Backend;
use harness_runtime::model::routing::Policy;
use rexy_protocol::{ChatGptModel, AUTO_MODEL};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Routing {
    fast: Option<Target>,
    balanced: Option<Target>,
    deep: Option<Target>,
    classifier: Option<Target>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
enum Target {
    Exact(String),
    Family(Family),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Family {
    family: String,
    version: String,
}

impl Routing {
    pub(super) fn overlay(primary: Option<&Self>, fallback: Option<&Self>) -> Option<Self> {
        match (primary, fallback) {
            (Some(primary), Some(fallback)) => Some(Self {
                fast: primary.fast.clone().or_else(|| fallback.fast.clone()),
                balanced: primary
                    .balanced
                    .clone()
                    .or_else(|| fallback.balanced.clone()),
                deep: primary.deep.clone().or_else(|| fallback.deep.clone()),
                classifier: primary
                    .classifier
                    .clone()
                    .or_else(|| fallback.classifier.clone()),
            }),
            (policy, None) | (None, policy) => policy.cloned(),
        }
    }

    pub(super) fn completed(&self, backend: Backend, official: bool) -> Option<Self> {
        let defaults = match (backend, official) {
            (Backend::Openai | Backend::Chatgpt, true) => Some(["luna", "sol", "astra", "luna"]),
            (Backend::Anthropic, true) => Some(["haiku", "sonnet", "opus", "haiku"]),
            _ => None,
        };
        let select = |target: &Option<Target>, index: usize| {
            target.clone().or_else(|| {
                Some(Target::Family(Family {
                    family: defaults?[index].into(),
                    version: "latest".into(),
                }))
            })
        };
        Some(Self {
            fast: Some(select(&self.fast, 0)?),
            balanced: Some(select(&self.balanced, 1)?),
            deep: Some(select(&self.deep, 2)?),
            classifier: Some(select(&self.classifier, 3)?),
        })
    }

    pub(super) fn foreign_to(&self, backend: Backend) -> bool {
        self.targets()
            .into_iter()
            .flatten()
            .any(|target| match target {
                Target::Exact(id) => match backend {
                    Backend::Anthropic => id.starts_with("gpt-"),
                    Backend::Openai | Backend::Chatgpt => id.starts_with("claude-"),
                },
                Target::Family(spec) => !valid_family(backend, &spec.family),
            })
    }

    pub(super) fn valid(&self, backend: Backend) -> bool {
        self.targets()
            .into_iter()
            .flatten()
            .all(|target| match target {
                Target::Exact(id) => {
                    !id.is_empty()
                        && id.len() <= 256
                        && id != AUTO_MODEL
                        && !id.chars().any(|ch| ch.is_control() || ch.is_whitespace())
                }
                Target::Family(spec) => {
                    valid_family(backend, &spec.family)
                        && (spec.version == "latest" || version(&spec.version, '.').is_some())
                }
            })
    }

    fn targets(&self) -> [Option<&Target>; 4] {
        [
            self.fast.as_ref(),
            self.balanced.as_ref(),
            self.deep.as_ref(),
            self.classifier.as_ref(),
        ]
    }

    pub(super) fn needs_catalog(&self) -> bool {
        self.targets()
            .into_iter()
            .any(|target| matches!(target, Some(Target::Family(_))))
    }

    pub(super) fn exact_work_models(&self) -> impl Iterator<Item = &str> {
        self.targets()
            .into_iter()
            .take(3)
            .filter_map(|target| match target {
                Some(Target::Exact(id)) => Some(id.as_str()),
                _ => None,
            })
    }

    pub(super) fn exact_balanced(&self) -> Option<&str> {
        match self.balanced.as_ref()? {
            Target::Exact(id) => Some(id),
            Target::Family(_) => None,
        }
    }

    pub(super) fn resolve(&self, backend: Backend, models: &[ChatGptModel]) -> Option<Policy> {
        let resolve = |target: &Option<Target>| match target.as_ref()? {
            Target::Exact(id) => Some(id.clone()),
            Target::Family(spec) => spec.resolve(backend, models),
        };
        Some(Policy {
            fast: resolve(&self.fast)?,
            balanced: resolve(&self.balanced)?,
            deep: resolve(&self.deep)?,
            classifier: resolve(&self.classifier)?,
        })
    }
}

fn valid_family(backend: Backend, name: &str) -> bool {
    match backend {
        Backend::Openai | Backend::Chatgpt => matches!(name, "luna" | "sol" | "terra" | "astra"),
        Backend::Anthropic => matches!(name, "haiku" | "sonnet" | "opus" | "fable"),
    }
}

// Current stable aliases have one or two short numeric components. In
// particular, an Anthropic date suffix is not a version component.
fn version(text: &str, separator: char) -> Option<(u32, u32)> {
    let component = |part: &str| {
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|ch| ch.is_ascii_digit()) {
            return None;
        }
        part.parse::<u32>().ok()
    };
    let (major, minor) = text.split_once(separator).unwrap_or((text, "0"));
    Some((component(major)?, component(minor)?))
}

impl Family {
    fn resolve(&self, backend: Backend, models: &[ChatGptModel]) -> Option<String> {
        if !valid_family(backend, &self.family) {
            return None;
        }
        let wanted = if self.version == "latest" {
            None
        } else {
            Some(version(&self.version, '.')?)
        };
        let anthropic_prefix = format!("claude-{}-", self.family);
        let openai_suffix = format!("-{}", self.family);
        models
            .iter()
            .filter_map(|model| {
                let number = match backend {
                    Backend::Anthropic => version(model.id.strip_prefix(&anthropic_prefix)?, '-')?,
                    Backend::Openai | Backend::Chatgpt => version(
                        model
                            .id
                            .strip_prefix("gpt-")?
                            .strip_suffix(&openai_suffix)?,
                        '.',
                    )?,
                };
                wanted
                    .is_none_or(|wanted| wanted == number)
                    .then_some((number, &model.id))
            })
            .max()
            .map(|(_, id)| id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models(ids: &[&str]) -> Vec<ChatGptModel> {
        ids.iter()
            .map(|id| ChatGptModel {
                id: (*id).into(),
                reasoning_efforts: Vec::new(),
                supports_reasoning_summaries: false,
                label: (*id).into(),
            })
            .collect()
    }

    #[test]
    fn official_openai_defaults_fill_around_classifier_override() -> Result<(), crate::Failure> {
        let routing: Routing = serde_json::from_value(serde_json::json!({
            "classifier": "private/classifier-preview",
            "deep": { "family": "astra", "version": "6.3" },
        }))?;
        let listed = models(&[
            "gpt-6-luna",
            "gpt-6.2-luna",
            "gpt-6.2-sol",
            "gpt-6.3-astra",
            "gpt-6.4-astra",
        ]);
        for backend in [Backend::Openai, Backend::Chatgpt] {
            let policy = routing
                .completed(backend, true)
                .and_then(|routing| routing.resolve(backend, &listed))
                .ok_or("missing OpenAI policy")?;
            assert_eq!(
                policy,
                Policy {
                    fast: "gpt-6.2-luna".into(),
                    balanced: "gpt-6.2-sol".into(),
                    deep: "gpt-6.3-astra".into(),
                    classifier: "private/classifier-preview".into(),
                }
            );
        }
        assert!(routing.completed(Backend::Openai, false).is_none());
        Ok(())
    }

    #[test]
    fn official_anthropic_defaults_allow_fable_override() -> Result<(), crate::Failure> {
        let listed = models(&[
            "claude-haiku-5-5",
            "claude-sonnet-5-5",
            "claude-opus-5-5",
            "claude-fable-5-2",
        ]);
        let backend = Backend::Anthropic;
        let policy = Routing::default()
            .completed(backend, true)
            .and_then(|routing| routing.resolve(backend, &listed))
            .ok_or("missing Anthropic default policy")?;
        assert_eq!(
            policy,
            Policy {
                fast: "claude-haiku-5-5".into(),
                balanced: "claude-sonnet-5-5".into(),
                deep: "claude-opus-5-5".into(),
                classifier: "claude-haiku-5-5".into(),
            }
        );
        let routing: Routing = serde_json::from_value(serde_json::json!({
            "deep": { "family": "fable", "version": "latest" },
        }))?;
        let overridden = routing
            .completed(backend, true)
            .and_then(|routing| routing.resolve(backend, &listed));
        assert_eq!(
            overridden,
            Some(Policy {
                deep: "claude-fable-5-2".into(),
                ..policy
            })
        );
        Ok(())
    }

    #[test]
    fn latest_compares_numeric_versions_and_excludes_variants() {
        let spec = Family {
            family: "astra".into(),
            version: "latest".into(),
        };
        let listed = models(&[
            "gpt-6.3-astra",
            "gpt-6.12-astra",
            "gpt-7-astra-pro",
            "gpt-8-astra-20270101",
            "other/gpt-9-astra",
        ]);
        assert_eq!(
            spec.resolve(Backend::Openai, &listed).as_deref(),
            Some("gpt-6.12-astra")
        );
        assert_eq!(spec.resolve(Backend::Anthropic, &listed), None);
    }

    #[test]
    fn anthropic_matches_only_the_requested_stable_version() {
        let spec = Family {
            family: "opus".into(),
            version: "5.5".into(),
        };
        let listed = models(&[
            "claude-opus-5-5-20270101",
            "claude-opus-5-6",
            "claude-opus-5-5",
        ]);
        assert_eq!(
            spec.resolve(Backend::Anthropic, &listed).as_deref(),
            Some("claude-opus-5-5")
        );
        assert_eq!(spec.resolve(Backend::Anthropic, &listed[..2]), None);
    }
}
