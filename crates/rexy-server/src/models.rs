use crate::{app, config::ModelProfile};
use harness_runtime::{
    model::{routing, Message, Provider, Request, Selection},
    worker,
};
use harness_store::{Error, Lease, Store};
use rexy_protocol::{ConnectionModel, ModelChoices, RemoteError, AUTO_MODEL};
use std::{path::Path, time::Duration};

#[derive(Clone)]
struct Connection {
    identity: String,
    label: String,
    profile: ModelProfile,
}

#[derive(Clone)]
pub(crate) struct State {
    default: Selection,
    connections: Vec<Connection>,
    unavailable: Vec<String>,
    window: worker::WindowPolicy,
}

impl State {
    pub(crate) fn new(
        default: Selection,
        profile: Option<ModelProfile>,
        workspace: &Path,
        window: worker::WindowPolicy,
    ) -> Self {
        let mut connections = Vec::new();
        let mut unavailable = Vec::new();
        if let Some(profile) = profile {
            for alternative in profile.alternatives(workspace) {
                if let Ok(provider) = alternative.connect_conversation(None) {
                    let identity = provider.selection().provider;
                    if identity == default.provider
                        || connections
                            .iter()
                            .any(|entry: &Connection| entry.identity == identity)
                    {
                        continue;
                    }
                    connections.push(Connection {
                        identity,
                        label: alternative.connection_label(),
                        profile: alternative,
                    });
                } else {
                    unavailable.push(format!(
                        "{} connection unavailable. Check its key and base URL.",
                        alternative.provider_name()
                    ));
                }
            }
            connections.insert(
                0,
                Connection {
                    identity: default.provider.clone(),
                    label: profile.connection_label(),
                    profile,
                },
            );
        }
        Self {
            default,
            connections,
            unavailable,
            window,
        }
    }

    fn identity(&self, store: &Store, session: &str) -> Result<String, Error> {
        Ok(store
            .session_connection(session)?
            .unwrap_or_else(|| self.default.provider.clone()))
    }

    fn connection(&self, identity: &str) -> Option<&Connection> {
        self.connections
            .iter()
            .find(|connection| connection.identity == identity)
    }

    /// Opens a separate provider request using host-owned instructions, not the
    /// work model's project or personal instructions.
    pub(crate) fn reviewer(
        &self,
        store: &Store,
        session: &str,
        instructions: &str,
    ) -> Option<Box<dyn Provider + Send>> {
        let identity = self.identity(store, session).ok()?;
        let profile = &self.connection(&identity)?.profile;
        let model = self.current(store, session).ok()?;
        let model = if model == AUTO_MODEL {
            profile.default_model().to_owned()
        } else {
            model
        };
        profile
            .with_instructions(instructions.into())
            .connect(Some(&model))
            .ok()
    }

    /// Captures the source session's model and connection for a new session.
    pub(crate) fn inherited_selection(
        &self,
        store: &Store,
        session: &str,
    ) -> Result<Option<Selection>, Error> {
        if self.connections.is_empty() {
            return Ok(None);
        }
        Ok(Some(Selection {
            provider: self.identity(store, session)?,
            model: self.current(store, session)?,
        }))
    }

    pub(crate) fn current(&self, store: &Store, session: &str) -> Result<String, Error> {
        let identity = self.identity(store, session)?;
        Ok(self.selected(store, session)?.unwrap_or_else(|| {
            self.connection(&identity).map_or_else(
                || self.default.model.clone(),
                |connection| connection.profile.default_model().to_owned(),
            )
        }))
    }

    pub(crate) fn selected(&self, store: &Store, session: &str) -> Result<Option<String>, Error> {
        let identity = self.identity(store, session)?;
        store.session_model(session, &identity)
    }

    /// Presents the explicit model choice and most recent routed model.
    pub(crate) fn display_selected(
        &self,
        store: &Store,
        session: &str,
    ) -> Result<Option<String>, Error> {
        let selected = self.selected(store, session)?;
        if selected.as_deref() != Some(AUTO_MODEL) {
            return Ok(selected);
        }
        let last = store.latest_model_route(session)?;
        let identity = self.identity(store, session)?;
        let decision = last
            .as_deref()
            .and_then(|bytes| serde_json::from_slice::<routing::Decision>(bytes).ok())
            .filter(|decision| decision.selection.provider == identity);
        Ok(Some(decision.map_or_else(
            || "Auto".into(),
            |decision| {
                let mut label =
                    format!("Auto · {:?} · {}", decision.tier, decision.selection.model);
                if decision.tools != routing::ToolProfile::General {
                    use std::fmt::Write as _;
                    let _ = write!(label, " · {:?}", decision.tools);
                }
                label
            },
        )))
    }

    /// Reports the total window for the selected or most recent routed work model.
    pub(crate) fn context_window(
        &self,
        store: &Store,
        session: &str,
    ) -> Result<Option<u32>, Error> {
        let identity = self.identity(store, session)?;
        let Some(connection) = self.connection(&identity) else {
            return Ok(None);
        };
        let mut model = self.current(store, session)?;
        if model == AUTO_MODEL {
            let last = store.latest_model_route(session)?;
            let Some(decision) = last
                .as_deref()
                .and_then(|bytes| serde_json::from_slice::<routing::Decision>(bytes).ok())
                .filter(|decision| decision.selection.provider == identity)
            else {
                return Ok(None);
            };
            model = decision.selection.model;
        }
        Ok(Some(self.window.effective_window(
            connection.profile.reported_context_window(&model),
        )))
    }

    pub(crate) fn label(&self, store: &Store, session: &str) -> Result<Option<String>, Error> {
        if self.connections.is_empty() {
            return Ok(None);
        }
        let identity = self.identity(store, session)?;
        Ok(Some(self.connection(&identity).map_or_else(
            || "Unavailable connection".into(),
            |connection| connection.label.clone(),
        )))
    }

    /// Separate evaluation and task profiles retain their configured provider.
    pub(crate) fn default_model(&self, store: &Store, session: &str) -> Result<String, Error> {
        Ok(store
            .session_model(session, &self.default.provider)?
            .filter(|model| model != AUTO_MODEL)
            .unwrap_or_else(|| self.default.model.clone()))
    }

    pub(crate) fn catalog(&self, store: &Store, session: &str) -> Result<Catalog, Error> {
        let selectable = !self.connections.is_empty();
        let identity = self.identity(store, session)?;
        let notice = if !selectable {
            Some("Offline sessions use the built-in model.".into())
        } else if self.connection(&identity).is_none() {
            Some("Selected connection unavailable. Choose another connection.".into())
        } else if !self.unavailable.is_empty() {
            Some(self.unavailable.join(" "))
        } else {
            None
        };
        Ok(Catalog {
            choices: ModelChoices {
                current: self.current(store, session)?,
                current_connection: identity,
                models: Vec::new(),
                selectable,
                notice,
            },
            connections: self.connections.clone(),
        })
    }

    pub(crate) fn select(
        &self,
        store: &mut Store,
        session: &str,
        model: &str,
        connection: Option<&str>,
    ) -> Result<(bool, bool), RemoteError> {
        let current = self
            .identity(store, session)
            .map_err(|error| app::store_error(&error))?;
        let identity = connection.unwrap_or(&current);
        let switching = current != identity;
        if !switching
            && self
                .current(store, session)
                .map_err(|error| app::store_error(&error))?
                == model
        {
            return Ok((false, false));
        }
        if self.connection(identity).is_none() {
            return Err(app::rpc_error(
                -32002,
                "The selected connection is unavailable.",
            ));
        }
        if model == AUTO_MODEL {
            if self
                .connection(identity)
                .and_then(|connection| connection.profile.routing())
                .is_none()
            {
                return Err(app::rpc_error(
                    -32602,
                    "Automatic routing is not configured for this connection.",
                ));
            }
            if store
                .latest_model_turn(session)
                .map_err(|error| app::store_error(&error))?
                .is_some_and(|turn| !turn.handled || turn.followup)
                || (switching
                    && store
                        .active_model_route(session)
                        .map_err(|error| app::store_error(&error))?
                        .is_some())
            {
                return Err(app::rpc_error(
                    -32002,
                    "Finish the current request before selecting Auto.",
                ));
            }
        }
        if model.is_empty()
            || model.len() > 256
            || model
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err(app::rpc_error(
                -32602,
                "Enter a model ID of up to 256 bytes without spaces.",
            ));
        }
        store
            .select_session_model(session, app::ACTOR, identity, model)
            .map(|retry| (true, retry.is_some()))
            .map_err(|error| match error {
                Error::RetryBusy => app::rpc_error(
                    -32002,
                    "A turn is running. Pause it or wait for it to stop.",
                ),
                _ => app::store_error(&error),
            })
    }
}

pub(crate) struct Catalog {
    choices: ModelChoices,
    connections: Vec<Connection>,
}

impl Catalog {
    pub(crate) fn resolve(mut self) -> ModelChoices {
        for connection in self.connections {
            let listed = match connection.profile.connect_conversation(None) {
                Ok(provider) if provider.selection().provider == connection.identity => {
                    connection.profile.catalog(Duration::from_secs(4))
                }
                _ => Ok(None),
            };
            let unavailable = !matches!(&listed, Ok(Some(models)) if !models.is_empty());
            let mut models = listed.ok().flatten().unwrap_or_default();
            models.retain(|model| model.id != AUTO_MODEL);
            if let Some(policy) = connection.profile.routing() {
                for model in [
                    connection.profile.default_model(),
                    &policy.fast,
                    &policy.balanced,
                    &policy.deep,
                ] {
                    if !models.iter().any(|entry| entry.id == model) {
                        models.push(rexy_protocol::ChatGptModel {
                            id: model.to_owned(),
                            label: model.to_owned(),
                        });
                    }
                }
                self.choices.models.push(ConnectionModel {
                    id: AUTO_MODEL.into(),
                    label: "Auto · semantic routing".into(),
                    connection: connection.identity.clone(),
                    provider: connection.label.clone(),
                });
            }
            if self.choices.current != AUTO_MODEL
                && connection.identity == self.choices.current_connection
                && !models.iter().any(|model| model.id == self.choices.current)
            {
                models.insert(
                    0,
                    rexy_protocol::ChatGptModel {
                        id: self.choices.current.clone(),
                        label: self.choices.current.clone(),
                    },
                );
            }
            self.choices
                .models
                .extend(models.into_iter().map(|model| ConnectionModel {
                    id: model.id,
                    label: model.label,
                    connection: connection.identity.clone(),
                    provider: connection.label.clone(),
                }));
            self.choices.models.push(ConnectionModel {
                id: String::new(),
                label: if unavailable {
                    "Enter model ID (no catalog)"
                } else {
                    "Enter model ID…"
                }
                .into(),
                connection: connection.identity,
                provider: connection.label,
            });
        }
        self.choices
    }
}

pub(crate) struct Pool {
    state: State,
    default: Box<dyn Provider + Send>,
    selected: Option<Box<dyn Provider + Send>>,
    revision: Option<String>,
    connection: Option<String>,
}

impl Pool {
    pub(crate) fn new(state: State, default: Box<dyn Provider + Send>) -> Self {
        Self {
            state,
            default,
            selected: None,
            revision: None,
            connection: None,
        }
    }

    /// Resolves the approved connection and model before request projection.
    pub(crate) fn route(
        &mut self,
        store: &mut Store,
        lease: &Lease,
        deadline: i64,
        guidance: Option<(String, String)>,
    ) -> Result<worker::ProviderRoute<'_>, worker::Error> {
        let session = lease.session();
        let identity = self.state.identity(store, session)?;
        let selected = self.state.current(store, session)?;
        let (model, source, tools, requires_plan) = if selected == AUTO_MODEL {
            let (model, source, tools, requires_plan) =
                self.auto_route(store, lease, &identity, deadline)?;
            (model, Some(source), tools, requires_plan)
        } else {
            (selected, None, routing::ToolProfile::General, false)
        };
        let provider = self.connect_selected(&identity, &model, guidance)?;
        Ok(worker::ProviderRoute {
            provider,
            source,
            tools,
            requires_plan,
        })
    }

    fn auto_route(
        &self,
        store: &mut Store,
        lease: &Lease,
        identity: &str,
        deadline: i64,
    ) -> Result<(String, i64, routing::ToolProfile, bool), worker::Error> {
        let profile = &self
            .state
            .connection(identity)
            .ok_or(worker::Error::ProviderUnavailable)?
            .profile;
        if profile.routing().is_none() {
            return Err(worker::Error::RoutingUnavailable);
        }
        store.import_inbox(lease, crate::now_ms())?;
        let settled = store.settled_model_source(lease.session())?;
        let active = store.active_model_route(lease.session())?;
        if let Some(record) = &active {
            if let Some(digest) = &record.response_digest {
                let decision: routing::Decision = serde_json::from_slice(&store.payload(digest)?)?;
                if decision.selection.provider != identity {
                    return Err(worker::Error::RoutingUnavailable);
                }
                let requires_plan = decision.requires_plan();
                return Ok((
                    decision.selection.model,
                    record.source_sequence,
                    decision.tools,
                    requires_plan,
                ));
            }
        } else if let Some(turn) = store
            .latest_model_turn(lease.session())?
            .filter(|turn| !turn.handled || turn.followup)
        {
            // Non-user work can also have a saved model request. Resolve that
            // call before routing a newly delivered message.
            let request: Request = serde_json::from_slice(
                &store.event_payload(lease.session(), turn.input_sequence)?,
            )?;
            return Ok((
                request.selection.model,
                turn.source_through,
                routing::ToolProfile::General,
                false,
            ));
        }

        let source = if let Some(record) = &active {
            record.source_sequence
        } else if let Some((source, _)) = store
            .latest_user_message(lease.session())?
            .filter(|(source, _)| *source > settled)
        {
            source
        } else {
            return Ok((
                profile.default_model().to_owned(),
                settled,
                routing::ToolProfile::General,
                false,
            ));
        };

        let decision = classify_route(store, lease, identity, deadline, source, profile, active)?;
        let requires_plan = decision.requires_plan();
        Ok((
            decision.selection.model,
            source,
            decision.tools,
            requires_plan,
        ))
    }

    fn connect_selected(
        &mut self,
        identity: &str,
        model: &str,
        guidance: Option<(String, String)>,
    ) -> Result<&mut dyn Provider, worker::Error> {
        if identity == self.state.default.provider
            && model == self.state.default.model
            && guidance.is_none()
        {
            return Ok(self.default.as_mut());
        }
        let revision = guidance.as_ref().map(|(revision, _)| revision.as_str());
        if self.connection.as_deref() != Some(identity)
            || self.revision.as_deref() != revision
            || self
                .selected
                .as_ref()
                .is_none_or(|provider| provider.selection().model != model)
        {
            let profile = self
                .state
                .connection(identity)
                .map(|connection| &connection.profile)
                .ok_or(worker::Error::ProviderUnavailable)?;
            let managed;
            let profile = if let Some((_, instructions)) = guidance.as_ref() {
                // Guidance changes the request revision, not the selected connection.
                let base = profile
                    .connect_conversation(Some(model))
                    .map_err(|_| worker::Error::ProviderUnavailable)?;
                if base.selection().provider != identity {
                    return Err(worker::Error::ProviderUnavailable);
                }
                managed = profile.with_instructions(instructions.clone());
                &managed
            } else {
                profile
            };
            let provider = profile
                .connect_conversation(Some(model))
                .map_err(|_| worker::Error::ProviderUnavailable)?;
            if guidance.is_none() && provider.selection().provider != identity {
                return Err(worker::Error::ProviderUnavailable);
            }
            self.selected = Some(provider);
            self.connection = Some(identity.to_owned());
            self.revision = guidance.map(|(revision, _)| revision);
        }
        self.selected
            .as_deref_mut()
            .map(|provider| provider as &mut dyn Provider)
            .ok_or(worker::Error::ProviderUnavailable)
    }
}

/// Replays or admits the exact classifier input and commits its result before
/// selecting a work provider. No storage transaction spans the provider call.
fn classify_route(
    store: &mut Store,
    lease: &Lease,
    identity: &str,
    deadline: i64,
    source: i64,
    profile: &ModelProfile,
    active: Option<harness_store::RouteRecord>,
) -> Result<routing::Decision, worker::Error> {
    let policy = profile.routing().ok_or(worker::Error::RoutingUnavailable)?;
    let saved = active
        .map(|record| {
            let bytes = store.payload(&record.request_digest)?;
            Ok::<routing::Input, worker::Error>(serde_json::from_slice(&bytes)?)
        })
        .transpose()?;
    let version = saved
        .as_ref()
        .map_or(routing::ClassifierVersion::ModelAndTools, |input| {
            input.version
        });
    let mut classifier = profile
        .connect_router(&policy.classifier, version)
        .map_err(|_| worker::Error::RoutingUnavailable)?;
    let input = if let Some(input) = saved {
        if input.connection != identity || &input.policy != policy {
            return Err(worker::Error::RoutingUnavailable);
        }
        input
    } else {
        let bytes = store.event_payload(lease.session(), source)?;
        let length = bytes.len().min(8192);
        let input = routing::Input {
            classifier: classifier.selection(),
            version,
            connection: identity.to_owned(),
            policy: policy.clone(),
            max_output_tokens: routing::CLASSIFIER_OUTPUT_LIMIT,
            message: Message {
                sequence: source,
                kind: "message".into(),
                goal_id: None,
                text: String::from_utf8_lossy(&bytes[..length]).into_owned(),
                truncated: length < bytes.len(),
                action_id: None,
                action_state: None,
            },
        };
        store.begin_model_route(lease, source, &serde_json::to_vec(&input)?, crate::now_ms())?;
        input
    };
    let remaining = deadline.saturating_sub(crate::now_ms()).min(10_000);
    let millis = u64::try_from(remaining).map_err(|_| worker::Error::RoutingUnavailable)?;
    if millis == 0 || store.worker_pause_requested(lease.session())? {
        return Err(worker::Error::RoutingUnavailable);
    }
    let decision = input
        .classify(classifier.as_mut(), Duration::from_millis(millis))
        .map_err(|_| worker::Error::RoutingUnavailable)?;
    store.finish_model_route(
        lease,
        source,
        &serde_json::to_vec(&decision)?,
        crate::now_ms(),
    )?;
    Ok(decision)
}
