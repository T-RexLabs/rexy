//! An immutable policy set shared by workers. Only the server constructs facts.
//! The caller resolves the session and command within its own workspace ledger.
use cedar_policy::{
    Authorizer, Context, Decision, Entities, EntityUid, PolicySet, Request, Schema, ValidationMode,
    Validator,
};
use std::sync::OnceLock;

const INVALID: &str = "command_policy_invalid";

struct Engine {
    schema: Schema,
    policies: PolicySet,
    authorizer: Authorizer,
    entities: Entities,
    principal: EntityUid,
    resource: EntityUid,
}

impl Engine {
    fn load(source: &str) -> Result<Self, crate::Failure> {
        let (schema, warnings) = Schema::from_cedarschema_str(include_str!("command.cedarschema"))?;
        if warnings.count() != 0 {
            return Err("Unexpected command schema warning".into());
        }
        let policies: PolicySet = source.parse()?;
        let validation = Validator::new(schema.clone()).validate(&policies, ValidationMode::Strict);
        if !validation.validation_passed() {
            return Err(format!("Invalid command policies: {validation:?}").into());
        }
        Ok(Self {
            schema,
            policies,
            authorizer: Authorizer::new(),
            entities: Entities::empty(),
            principal: r#"Session::"current""#.parse()?,
            resource: r#"Command::"requested""#.parse()?,
        })
    }

    fn permits(&self, action: &str, context: &Context) -> Result<bool, &'static str> {
        let request = Request::new(
            self.principal.clone(),
            format!("Action::{action:?}").parse().map_err(|_| INVALID)?,
            self.resource.clone(),
            context.clone(),
            Some(&self.schema),
        )
        .map_err(|_| INVALID)?;
        let response = self
            .authorizer
            .is_authorized(&request, &self.policies, &self.entities);
        // Cedar skips policies with evaluation errors. A skipped prohibition
        // must never turn into an execution or an approval offer.
        if response.diagnostics().errors().next().is_some() {
            return Err(INVALID);
        }
        Ok(response.decision() == Decision::Allow)
    }
}

pub(super) fn permits(context: &Context, action: &str) -> Result<bool, &'static str> {
    static POLICY: OnceLock<Result<Engine, &'static str>> = OnceLock::new();
    let engine = POLICY.get_or_init(|| {
        Engine::load(include_str!("command.cedar")).map_err(|error| {
            eprintln!("Rexy command policy: {error}");
            INVALID
        })
    });
    engine
        .as_ref()
        .map_err(|error| *error)?
        .permits(action, context)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_policies_and_incomplete_context_cannot_authorize() -> Result<(), crate::Failure> {
        assert!(Engine::load("permit(principal,action,resource) when { context.typo };").is_err());
        let engine = Engine::load(include_str!("command.cedar"))?;
        assert_eq!(engine.permits("Execute", &Context::empty()), Err(INVALID));
        assert_eq!(engine.permits("Missing", &Context::empty()), Err(INVALID));
        Ok(())
    }
}
