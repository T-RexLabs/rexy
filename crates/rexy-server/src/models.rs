use crate::{app, config::ModelProfile};
use harness_runtime::{
    model::{Provider, Selection},
    worker,
};
use harness_store::{Error, Store};
use rexy_protocol::{ConnectionModel, ModelChoices, RemoteError};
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
}

impl State {
    pub(crate) fn new(default: Selection, profile: Option<ModelProfile>, workspace: &Path) -> Self {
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
        Ok(self
            .selected(store, session)?
            .unwrap_or_else(|| self.default.model.clone()))
    }

    pub(crate) fn selected(&self, store: &Store, session: &str) -> Result<Option<String>, Error> {
        let identity = self.identity(store, session)?;
        store.session_model(session, &identity)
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
            if connection.identity == self.choices.current_connection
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

    pub(crate) fn route(
        &mut self,
        store: &Store,
        session: &str,
    ) -> Result<&mut dyn Provider, worker::Error> {
        self.route_with_guidance(store, session, None)
    }

    pub(crate) fn route_with_guidance(
        &mut self,
        store: &Store,
        session: &str,
        guidance: Option<(String, String)>,
    ) -> Result<&mut dyn Provider, worker::Error> {
        let identity = self.state.identity(store, session)?;
        let model = self.state.current(store, session)?;
        if identity == self.state.default.provider
            && model == self.state.default.model
            && guidance.is_none()
        {
            return Ok(self.default.as_mut());
        }
        let revision = guidance.as_ref().map(|(revision, _)| revision.as_str());
        if self.connection.as_deref() != Some(&identity)
            || self.revision.as_deref() != revision
            || self
                .selected
                .as_ref()
                .is_none_or(|provider| provider.selection().model != model)
        {
            let profile = self
                .state
                .connection(&identity)
                .map(|connection| &connection.profile)
                .ok_or(worker::Error::ProviderUnavailable)?;
            let managed;
            let profile = if let Some((_, instructions)) = guidance.as_ref() {
                // Guidance changes the request revision, not the selected connection.
                let base = profile
                    .connect_conversation(Some(&model))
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
                .connect_conversation(Some(&model))
                .map_err(|_| worker::Error::ProviderUnavailable)?;
            if guidance.is_none() && provider.selection().provider != identity {
                return Err(worker::Error::ProviderUnavailable);
            }
            self.selected = Some(provider);
            self.connection = Some(identity);
            self.revision = guidance.map(|(revision, _)| revision);
        }
        self.selected
            .as_deref_mut()
            .map(|provider| provider as &mut dyn Provider)
            .ok_or(worker::Error::ProviderUnavailable)
    }
}
