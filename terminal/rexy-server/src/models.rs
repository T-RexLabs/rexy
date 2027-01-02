use crate::{
    app,
    config::{ModelProfile, OpenAiProtocol},
};
use harness_runtime::{
    model::{routing, Message, Provider, Request, Selection},
    worker,
};
use harness_store::{Error, Lease, Store};
use rexy_protocol::{ConnectionModel, ModelCatalogSnapshot, ModelChoices, RemoteError, AUTO_MODEL};
use std::{path::Path, time::Duration};

/// Only interactive sessions opt into stable connection IDs. Other SDK hosts,
/// including evaluations, continue to pin the full prompt revision.
fn interactive_selection(provider: &dyn Provider) -> Selection {
    let mut selection = provider.selection();
    if let Some(identity) = provider.session_connections().first() {
        selection.provider.clone_from(identity);
    }
    selection
}

#[derive(Clone)]
struct Connection {
    identity: String,
    aliases: Vec<String>,
    label: String,
    profile: ModelProfile,
    alternate: Option<GatewayConnection>,
}

#[derive(Clone)]
struct GatewayConnection {
    identity: String,
    aliases: Vec<String>,
    profile: ModelProfile,
    protocol: OpenAiProtocol,
}

impl Connection {
    fn new(provider: &dyn Provider, mut profile: ModelProfile) -> Self {
        let label = profile.connection_label();
        let mut alternate = None;
        // Keep both wire identities addressable so a saved request can replay
        // with its original adapter after the default changes.
        if let Some((primary, variant, protocol)) = profile.gateway_profiles() {
            if let Ok(provider) = variant.connect_for_catalog() {
                alternate = Some(GatewayConnection {
                    identity: interactive_selection(provider.as_ref()).provider,
                    aliases: provider.session_connections().to_vec(),
                    profile: variant,
                    protocol,
                });
                profile = primary;
            }
        }
        Self {
            identity: interactive_selection(provider).provider,
            aliases: provider.session_connections().to_vec(),
            label,
            profile,
            alternate,
        }
    }

    fn profile(&self, identity: &str) -> Option<&ModelProfile> {
        if self.identity == identity || self.aliases.iter().any(|id| id == identity) {
            return Some(&self.profile);
        }
        self.alternate
            .as_ref()
            .filter(|alternate| {
                alternate.identity == identity || alternate.aliases.iter().any(|id| id == identity)
            })
            .map(|alternate| &alternate.profile)
    }

    fn preferred_identity(&self, model: &str) -> &str {
        self.alternate
            .as_ref()
            .filter(|alternate| alternate.protocol == OpenAiProtocol::gateway_default(model))
            .map_or(&self.identity, |alternate| &alternate.identity)
    }

    fn effort_levels(
        model: &str,
        listed: &[rexy_protocol::ChatGptModel],
        official: bool,
    ) -> Vec<String> {
        if model.is_empty() || model == AUTO_MODEL {
            return Vec::new();
        }
        if official {
            return ModelProfile::official_api_efforts(model)
                .iter()
                .map(ToString::to_string)
                .collect();
        }
        listed
            .iter()
            .find(|entry| entry.id == model)
            .map_or_else(Vec::new, |entry| entry.reasoning_efforts.clone())
    }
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
        provider: &dyn Provider,
        profile: Option<ModelProfile>,
        workspace: &Path,
        window: worker::WindowPolicy,
    ) -> Self {
        let default = interactive_selection(provider);
        let mut connections = Vec::new();
        let mut unavailable = Vec::new();
        if let Some(profile) = profile {
            for alternative in profile.alternatives(workspace) {
                if let Ok(provider) = alternative.connect_for_catalog() {
                    let identity = interactive_selection(provider.as_ref()).provider;
                    if identity == default.provider
                        || connections
                            .iter()
                            .any(|entry: &Connection| entry.identity == identity)
                    {
                        continue;
                    }
                    connections.push(Connection::new(provider.as_ref(), alternative));
                } else {
                    unavailable.push(format!(
                        "{} connection unavailable. Check its key and base URL.",
                        alternative.provider_name()
                    ));
                }
            }
            connections.insert(0, Connection::new(provider, profile));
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
            .or_else(|| {
                self.connections
                    .iter()
                    .find(|connection| connection.profile(identity).is_some())
            })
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
        let profile = self.connection(&identity)?.profile(&identity)?;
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
        let provider = self.identity(store, session)?;
        let model = self.current(store, session)?;
        let reasoning_effort = store.session_reasoning_effort(session, &provider, &model)?;
        Ok(Some(Selection {
            provider,
            model,
            reasoning_effort,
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
        let current = self.identity(store, session)?;
        let identity = self
            .connection(&self.default.provider)
            .filter(|connection| connection.profile(&current).is_some())
            .map_or(&self.default.provider, |_| &current);
        Ok(store
            .session_model(session, identity)?
            .filter(|model| model != AUTO_MODEL)
            .unwrap_or_else(|| self.default.model.clone()))
    }

    pub(crate) fn catalog(&self, store: &Store, session: &str) -> Result<Catalog, Error> {
        let selectable = !self.connections.is_empty();
        let identity = self.identity(store, session)?;
        let current = self.current(store, session)?;
        let current_effort = store.session_reasoning_effort(session, &identity, &current)?;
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
                current,
                current_effort,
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
        effort: Option<&str>,
    ) -> Result<(bool, bool), RemoteError> {
        let current = self
            .identity(store, session)
            .map_err(|error| app::store_error(&error))?;
        let identity = connection.unwrap_or(&current);
        let connection = self.connection(identity);
        let identity = match connection {
            Some(connection) if model != AUTO_MODEL && effort.is_none() => {
                connection.preferred_identity(model)
            }
            _ => identity,
        };
        let switching = current != identity;
        let same_target = !switching
            && self
                .current(store, session)
                .map_err(|error| app::store_error(&error))?
                == model;
        let old_effort = store
            .session_reasoning_effort(session, identity, model)
            .map_err(|error| app::store_error(&error))?;
        let override_effort = effort.filter(|value| *value != "default");
        if same_target && override_effort.is_none() && (effort.is_none() || old_effort.is_none()) {
            return Ok((false, false));
        }
        let connection = connection
            .ok_or_else(|| app::rpc_error(-32002, "The selected connection is unavailable."))?;
        if let Some(value) = override_effort {
            let profile = connection
                .profile(identity)
                .ok_or_else(|| app::rpc_error(-32002, "The selected connection is unavailable."))?;
            let catalog = profile.catalog_view(None);
            let official = profile.is_official_openai_api();
            let levels = Connection::effort_levels(model, catalog.models(), official);
            if !levels.iter().any(|level| level == value) {
                return Err(app::rpc_error(
                    -32602,
                    "This model and connection do not offer the selected reasoning effort.",
                ));
            }
        }
        if same_target && override_effort == old_effort.as_deref() {
            return Ok((false, false));
        }
        if model == AUTO_MODEL {
            if !connection.profile.offers_auto() {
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
            .select_session_model_with_effort(session, app::ACTOR, identity, model, override_effort)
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
    pub(crate) fn resolve(self) -> ModelChoices {
        self.render(CatalogMode::Legacy).choices
    }

    pub(crate) fn snapshot(self, refresh: Option<bool>) -> ModelCatalogSnapshot {
        self.render(CatalogMode::Snapshot(refresh))
    }

    fn render(self, mode: CatalogMode) -> ModelCatalogSnapshot {
        let Self {
            mut choices,
            connections,
        } = self;
        let mut pending = false;
        let mut notices: Vec<_> = choices.notice.take().into_iter().collect();
        // Bound discovery rows in the aggregate RPC frame, not just on disk.
        let row_budget = 1536 / connections.len().max(1);
        let timeout = Duration::from_secs(4);
        let connections = connections
            .into_iter()
            .filter_map(|connection| {
                if !connection
                    .profile
                    .connect_for_catalog()
                    .is_ok_and(|provider| {
                        interactive_selection(provider.as_ref()).provider == connection.identity
                    })
                {
                    notices.push(format!("{} connection unavailable.", connection.label));
                    return None;
                }
                let view = match mode {
                    CatalogMode::Legacy => connection.profile.start_catalog(false, timeout),
                    CatalogMode::Snapshot(Some(force)) => {
                        connection.profile.start_catalog(force, timeout)
                    }
                    CatalogMode::Snapshot(None) => connection.profile.catalog_view(None),
                };
                Some((connection, view))
            })
            .collect::<Vec<_>>();
        let wait_until = std::time::Instant::now() + timeout;
        for (connection, view) in connections {
            let view = if matches!(mode, CatalogMode::Legacy) && view.pending() {
                let remaining = wait_until.saturating_duration_since(std::time::Instant::now());
                connection.profile.wait_catalog(remaining)
            } else {
                view
            };
            pending |= view.pending();
            if view.stale() {
                notices.push(format!(
                    "{}: showing stale models{}.",
                    connection.label,
                    if view.failed() {
                        " (refresh failed)"
                    } else {
                        ""
                    }
                ));
            } else if view.failed() {
                notices.push(format!("{}: model catalog unavailable.", connection.label));
            }
            connection.append_models(&mut choices, view.models(), row_budget);
        }
        if !notices.is_empty() {
            choices.notice = Some(notices.join(" "));
        }
        ModelCatalogSnapshot { choices, pending }
    }
}

#[derive(Clone, Copy)]
enum CatalogMode {
    Legacy,
    Snapshot(Option<bool>),
}

impl Connection {
    fn append_models(
        &self,
        choices: &mut ModelChoices,
        listed: &[rexy_protocol::ChatGptModel],
        budget: usize,
    ) {
        let official = self.profile.is_official_openai_api();
        let row = |id: &str, label: &str, identity: &str| ConnectionModel {
            id: id.into(),
            label: label.into(),
            connection: identity.into(),
            provider: self.label.clone(),
            reasoning_efforts: Self::effort_levels(id, listed, official),
        };
        let current = self.profile(&choices.current_connection).is_some();
        if self.profile.offers_auto() || (current && choices.current == AUTO_MODEL) {
            let identity = if current && choices.current == AUTO_MODEL {
                &choices.current_connection
            } else {
                &self.identity
            };
            choices
                .models
                .push(row(AUTO_MODEL, "Auto · semantic routing", identity));
        }
        let mut ids = std::collections::HashSet::new();
        if current && choices.current != AUTO_MODEL {
            ids.insert(choices.current.as_str());
            choices.models.push(row(
                &choices.current,
                &choices.current,
                &choices.current_connection,
            ));
        }
        for model in listed.iter().take(budget) {
            if ids.insert(model.id.as_str()) {
                choices.models.push(row(
                    &model.id,
                    &model.label,
                    self.preferred_identity(&model.id),
                ));
            }
        }
        let local = std::iter::once(self.profile.default_model())
            .chain(self.profile.exact_routing_models());
        for id in local.filter(|id| *id != "default") {
            if ids.insert(id) {
                choices
                    .models
                    .push(row(id, id, self.preferred_identity(id)));
            }
        }
        let label = if listed.is_empty() {
            "Enter model ID (no catalog)"
        } else {
            "Enter model ID…"
        };
        choices.models.push(row("", label, &self.identity));
    }
}

pub(crate) struct Pool {
    pub(crate) timings: Option<crate::timings::Samples>,
    state: State,
    default: Box<dyn Provider + Send>,
    selected: Option<Box<dyn Provider + Send>>,
    revision: Option<String>,
    connection: Option<String>,
}

fn pending_selection(store: &Store, session: &str) -> Result<Option<Selection>, worker::Error> {
    #[derive(serde::Deserialize)]
    struct Saved {
        selection: Selection,
    }

    let Some(turn) = store
        .latest_model_turn(session)?
        .filter(|turn| !turn.handled || turn.followup)
    else {
        return Ok(None);
    };
    let bytes = store.event_payload(session, turn.input_sequence)?;
    Ok(Some(serde_json::from_slice::<Saved>(&bytes)?.selection))
}

fn bind_guidance(
    provider: &mut dyn Provider,
    store: &Store,
    session: &str,
) -> Result<(), worker::Error> {
    let current = interactive_selection(provider);
    if let Some(saved) = pending_selection(store, session)? {
        if saved.model == current.model
            && saved.reasoning_effort == current.reasoning_effort
            && provider.bind_session_connection(&saved.provider)
        {
            return Ok(());
        }
    }
    if !provider.bind_session_connection(&current.provider) {
        return Err(worker::Error::ProviderUnavailable);
    }
    Ok(())
}

impl Pool {
    pub(crate) fn new(state: State, default: Box<dyn Provider + Send>) -> Self {
        Self {
            state,
            default,
            selected: None,
            timings: None,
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
        let explicit = store.session_connection(session)?;
        let identity = match explicit {
            Some(identity) => identity,
            None => self.default_identity(store, session)?,
        };
        let selected = self.state.current(store, session)?;
        let (identity, model, source, tools, requires_plan) = if selected == AUTO_MODEL {
            let (model, source, tools, requires_plan) =
                self.auto_route(store, lease, &identity, deadline)?;
            let connection = self
                .state
                .connection(&identity)
                .ok_or(worker::Error::ProviderUnavailable)?;
            (
                Self::routed_identity(store, session, connection, &identity, &model)?,
                model,
                Some(source),
                tools,
                requires_plan,
            )
        } else {
            (
                identity,
                selected,
                None,
                routing::ToolProfile::General,
                false,
            )
        };
        let effort = store.session_reasoning_effort(session, &identity, &model)?;
        let managed = guidance.is_some();
        let provider = self.connect_selected(&identity, &model, effort.as_deref(), guidance)?;
        if managed && !provider.bind_session_connection(&identity) {
            // Approved guidance can have a different instruction digest from
            // the base connection. Verify the work adapter independently.
            bind_guidance(provider, store, session)?;
        }
        Ok(worker::ProviderRoute {
            provider,
            source,
            tools,
            requires_plan,
        })
    }

    /// Sessions that never used the picker have no explicit selection. Only
    /// the configured default adapter may recognize their unfinished request.
    fn default_identity(&self, store: &Store, session: &str) -> Result<String, worker::Error> {
        let default = &self.state.default;
        if !self.default.session_connections().is_empty() {
            if let Some(saved) = pending_selection(store, session)? {
                if saved.model == default.model
                    && self.default.session_connections().contains(&saved.provider)
                {
                    return Ok(saved.provider);
                }
            }
        }
        Ok(default.provider.clone())
    }

    fn routed_identity(
        store: &Store,
        session: &str,
        connection: &Connection,
        identity: &str,
        model: &str,
    ) -> Result<String, worker::Error> {
        if connection.alternate.is_none() {
            return Ok(identity.to_owned());
        }
        if let Some(saved) = pending_selection(store, session)? {
            if saved.model == model && connection.profile(&saved.provider).is_some() {
                return Ok(saved.provider);
            }
        }
        Ok(connection.preferred_identity(model).to_owned())
    }

    fn auto_route(
        &self,
        store: &mut Store,
        lease: &Lease,
        identity: &str,
        deadline: i64,
    ) -> Result<(String, i64, routing::ToolProfile, bool), worker::Error> {
        let connection = self
            .state
            .connection(identity)
            .ok_or(worker::Error::ProviderUnavailable)?;
        let profile = &connection.profile;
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

        let decision = classify_route(
            store,
            lease,
            (identity, connection),
            deadline,
            source,
            active,
            self.timings.as_ref(),
        )?;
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
        effort: Option<&str>,
        guidance: Option<(String, String)>,
    ) -> Result<&mut dyn Provider, worker::Error> {
        if identity == self.state.default.provider
            && model == self.state.default.model
            && effort.is_none()
            && guidance.is_none()
        {
            if !self.default.bind_session_connection(identity) {
                return Err(worker::Error::ProviderUnavailable);
            }
            return Ok(self.default.as_mut());
        }
        let revision = guidance.as_ref().map(|(revision, _)| revision.as_str());
        if self.connection.as_deref() != Some(identity)
            || self.revision.as_deref() != revision
            || self.selected.as_ref().is_none_or(|provider| {
                let selection = provider.selection();
                selection.model != model || selection.reasoning_effort.as_deref() != effort
            })
        {
            let profile = self
                .state
                .connection(identity)
                .and_then(|connection| connection.profile(identity))
                .ok_or(worker::Error::ProviderUnavailable)?;
            let managed;
            let profile = if let Some((_, instructions)) = guidance.as_ref() {
                // Guidance changes the request revision, not the selected connection.
                let mut base = profile
                    .connect_conversation(Some(model))
                    .map_err(|_| worker::Error::ProviderUnavailable)?;
                if !base.bind_session_connection(identity) {
                    return Err(worker::Error::ProviderUnavailable);
                }
                managed = profile.with_instructions(instructions.clone());
                &managed
            } else {
                profile
            };
            let mut provider = profile
                .connect_conversation(Some(model))
                .map_err(|_| worker::Error::ProviderUnavailable)?;
            if let Some(effort) = effort {
                provider
                    .set_session_effort(effort)
                    .map_err(|_| worker::Error::ProviderUnavailable)?;
            }
            if guidance.is_none() && !provider.bind_session_connection(identity) {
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
    (identity, connection): (&str, &Connection),
    deadline: i64,
    source: i64,
    active: Option<harness_store::RouteRecord>,
    timings: Option<&crate::timings::Samples>,
) -> Result<routing::Decision, worker::Error> {
    let profile = connection
        .profile(identity)
        .ok_or(worker::Error::ProviderUnavailable)?;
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
    let policy = if let Some(input) = &saved {
        if input.connection != identity {
            return Err(worker::Error::RoutingUnavailable);
        }
        input.policy.clone()
    } else {
        let remaining = deadline.saturating_sub(crate::now_ms()).clamp(0, 4_000);
        let millis = u64::try_from(remaining).map_err(|_| worker::Error::RoutingUnavailable)?;
        if millis == 0 || store.worker_pause_requested(lease.session())? {
            return Err(worker::Error::RoutingUnavailable);
        }
        profile
            .resolve_routing(Duration::from_millis(millis))
            .ok_or(worker::Error::RoutingUnavailable)?
    };
    let classifier_identity = connection.preferred_identity(&policy.classifier);
    let classifier_profile = connection
        .profile(classifier_identity)
        .ok_or(worker::Error::RoutingUnavailable)?;
    let mut classifier = classifier_profile
        .connect_router(&policy.classifier, version)
        .map_err(|_| worker::Error::RoutingUnavailable)?;
    // The classifier has its own instructions and possibly a different gateway
    // protocol. Reuse its saved identity only if that adapter verifies it.
    let target = saved.as_ref().map_or_else(
        || interactive_selection(classifier.as_ref()).provider,
        |input| input.classifier.provider.clone(),
    );
    if !classifier.bind_session_connection(&target) {
        if classifier_identity == identity {
            return Err(worker::Error::RoutingUnavailable);
        }
        classifier = profile
            .connect_router(&policy.classifier, version)
            .map_err(|_| worker::Error::RoutingUnavailable)?;
        if !classifier.bind_session_connection(&target) {
            return Err(worker::Error::RoutingUnavailable);
        }
    }
    let input = if let Some(input) = saved {
        input
    } else {
        let bytes = store.event_payload(lease.session(), source)?;
        let length = bytes.len().min(8192);
        let input = routing::Input {
            classifier: classifier.selection(),
            version,
            effort: classifier.classifier_effort(),
            connection: identity.to_owned(),
            policy,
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
    let start = timings.map(|_| std::time::Instant::now());
    let result = input.classify(classifier.as_mut(), Duration::from_millis(millis));
    if let (Some(start), Some(samples)) = (start, timings) {
        use harness_runtime::gateway::{Operation, Timing};
        let mut sample = Timing::new(source, Operation::Classify, start, result.is_err());
        if let Ok(decision) = &result {
            sample.usage(decision.usage);
        }
        samples.record(lease.session(), sample);
    }
    let decision = result.map_err(|error| worker::Error::RoutingClassifierFailed(error.code))?;
    store.finish_model_route(
        lease,
        source,
        &serde_json::to_vec(&decision)?,
        crate::now_ms(),
    )?;
    Ok(decision)
}
