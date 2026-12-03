use crate::{app, auth, config::ModelProfile};
use harness_runtime::{
    model::{Provider, Selection},
    worker,
};
use harness_store::{Error, Store};
use rexy_protocol::{ModelChoices, RemoteError};
use std::time::Duration;

#[derive(Clone)]
pub(crate) struct State {
    default: Selection,
    profile: Option<ModelProfile>,
}

impl State {
    pub(crate) fn new(default: Selection, profile: Option<ModelProfile>) -> Self {
        Self { default, profile }
    }

    pub(crate) fn current(&self, store: &Store, session: &str) -> Result<String, Error> {
        Ok(self
            .selected(store, session)?
            .unwrap_or_else(|| self.default.model.clone()))
    }

    pub(crate) fn selected(&self, store: &Store, session: &str) -> Result<Option<String>, Error> {
        store.session_model(session, &self.default.provider)
    }

    pub(crate) fn catalog(&self, store: &Store, session: &str) -> Result<Catalog, Error> {
        let selectable = self.profile.is_some();
        Ok(Catalog {
            choices: ModelChoices {
                current: self.current(store, session)?,
                models: Vec::new(),
                selectable,
                notice: Some(if selectable {
                    "Enter a model ID for the configured provider.".into()
                } else {
                    "Offline sessions use the built-in model.".into()
                }),
            },
            account: self
                .profile
                .as_ref()
                .and_then(ModelProfile::chatgpt_account)
                .map(str::to_owned),
        })
    }

    pub(crate) fn select(
        &self,
        store: &mut Store,
        session: &str,
        model: &str,
    ) -> Result<(bool, bool), RemoteError> {
        if self
            .current(store, session)
            .map_err(|error| app::store_error(&error))?
            == model
        {
            return Ok((false, false));
        }
        if self.profile.is_none() {
            return Err(app::rpc_error(
                -32002,
                "Offline sessions use the built-in model.",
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
            .select_session_model(session, app::ACTOR, &self.default.provider, model)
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
    account: Option<String>,
}

impl Catalog {
    pub(crate) fn resolve(mut self) -> ModelChoices {
        if let Some(account) = &self.account {
            match auth::account_models(account, Duration::from_secs(4)) {
                Ok(Some(models)) if !models.is_empty() => {
                    self.choices.models = models;
                    self.choices.notice = None;
                }
                _ => {
                    self.choices.notice =
                        Some("ChatGPT catalog unavailable. Enter a model ID or retry.".into());
                }
            }
        }
        self.choices
    }
}

pub(crate) struct Pool {
    state: State,
    default: Box<dyn Provider + Send>,
    selected: Option<Box<dyn Provider + Send>>,
    revision: Option<String>,
}

impl Pool {
    pub(crate) fn new(state: State, default: Box<dyn Provider + Send>) -> Self {
        Self {
            state,
            default,
            selected: None,
            revision: None,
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
        let model = self.state.current(store, session)?;
        if model == self.state.default.model && guidance.is_none() {
            return Ok(self.default.as_mut());
        }
        let revision = guidance.as_ref().map(|(revision, _)| revision.as_str());
        if self.revision.as_deref() != revision
            || self
                .selected
                .as_ref()
                .is_none_or(|provider| provider.selection().model != model)
        {
            let profile = self
                .state
                .profile
                .as_ref()
                .ok_or(worker::Error::ProviderUnavailable)?;
            let managed;
            let profile = if let Some((_, instructions)) = guidance.as_ref() {
                managed = profile.with_instructions(instructions.clone());
                &managed
            } else {
                profile
            };
            let provider = profile
                .connect_conversation(Some(&model))
                .map_err(|_| worker::Error::ProviderUnavailable)?;
            if guidance.is_none() && provider.selection().provider != self.state.default.provider {
                return Err(worker::Error::ProviderUnavailable);
            }
            self.selected = Some(provider);
            self.revision = guidance.map(|(revision, _)| revision);
        }
        self.selected
            .as_deref_mut()
            .map(|provider| provider as &mut dyn Provider)
            .ok_or(worker::Error::ProviderUnavailable)
    }
}
