//! `SQLite` storage for durable harness sessions.
//!
//! The caller supplies authorized identities, approved contract references and
//! Unix millisecond timestamps. Each write finishes its transaction before
//! the caller can begin external work.

mod actions;
mod activations;
mod admission;
mod attempts;
mod children;
mod context_search;
mod conversation_forks;
mod goals;
mod history;
mod memory;
mod message_queue;
mod migrations;
mod notifications;
mod operator_commands;
mod scheduler;
mod session_activity;
mod session_models;
mod session_preferences;
mod session_tags;
mod session_view;
mod snapshots;
pub use message_queue::QueuedMessage;
pub use session_activity::ActiveWork;
pub use session_view::{ConversationView, SessionDetails, SessionTitleReader};
mod routing;
mod timers;
mod tool_history;
mod triage;
mod turn_actions;
mod turns;
pub mod verification;

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use std::{path::Path, time::Duration};

pub use actions::{Action, ActionIntent, ActionOutcome, ActionStart, ActionState};
pub use activations::{Activation, ActivationReason, ActivationStatus};
pub use admission::{Admission, ContractPin, GoalKind, Message, Submission, ToolPin};
pub use attempts::{Attempt, Retry, RetryReceipt};
pub use children::{
    ChildInstruction, ChildStatus, ChildThread, ImportedChildResult, ParentLink, ADVISORY_CONTRACT,
    ADVISORY_KIND, EXPLORER_CONTRACT, EXPLORER_KIND, EXPLORER_TOOLS, IMPLEMENTATION_CONTRACT,
    IMPLEMENTATION_KIND, IMPLEMENTATION_TOOLS,
};
pub use context_search::{ContextMatch, ContextSearch, WebSearchHit};
pub use goals::{PinnedTool, StoredGoal};
pub use harness_core::{AttemptStatus, GoalStatus, Verdict};
pub use history::{ConversationUsage, Event, EventKind, ModelEventKind, PendingQuestion};
pub use memory::{MemoryItem, MemoryScope, MemoryStore};
pub use notifications::GoalNotification;
pub use routing::RouteRecord;
pub use scheduler::{ClaimScope, Lease, RunOutcome, RunTiming};
pub use timers::{GoalTimer, Timer};
pub use tool_history::{SavedToolObservation, ToolObservation, ToolResultPage};
pub use triage::TriageRecord;
pub use turn_actions::{TurnAction, TurnActionIntent, TurnActionStart};
pub use turns::{
    ContextRecord, ModelContext, ModelTurn, PendingTaskDraft, PlanUpdate, ReviewActivity,
    ReviewProgress, Suspension, TaskQualification, DEADLINE_RETRY_SCHEDULED,
};

/// A file-backed store. Open a separate connection for each worker.
pub struct Store {
    connection: Connection,
    child_claim_floor: Option<i64>,
}

/// An operation rejected by the store.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// `SQLite` rejected the operation.
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
    /// This process cannot safely open the database.
    #[error("unsupported database schema version {0}")]
    SchemaVersion(i64),
    /// The migrated database contains a broken foreign key.
    #[error("migration left a broken foreign key in table {0}")]
    MigrationIntegrity(String),
    /// The caller reused a key with different request or message data.
    #[error("idempotency key was already used for different data")]
    IdempotencyConflict,
    /// The worker no longer holds a current lease.
    #[error("session lease is stale")]
    StaleLease,
    /// The actor or session does not own this goal.
    #[error("goal is unavailable to the caller")]
    GoalUnavailable,
    /// The goal has stopped accepting new work.
    #[error("goal does not accept new work")]
    GoalInactive,
    /// A worker or an earlier model turn still has work for this session.
    #[error("retry requires a session with no active run or unfinished work")]
    RetryBusy,
    /// An uncertain tool effect needs a recorded owner decision before retry.
    #[error("the owner must confirm it is safe to retry after an uncertain effect")]
    RetryUncertain,
    /// A child must start in a separate, newly created session.
    #[error("child work requires a new session")]
    ChildSessionExists,
    /// There are already too many open children for this parent attempt.
    #[error("the parent attempt has reached its child limit")]
    ChildCapacity,
    /// This goal has no matching pinned tool version.
    #[error("tool version is not approved for the goal")]
    ToolUnapproved,
    /// The model turn is already open, handled, or no longer current.
    #[error("invalid model turn transition")]
    TurnState,
    /// The action is absent, belongs to another session, or has a recorded result.
    #[error("action has no outstanding dispatch for this session")]
    NoOutstandingAction,
    /// A required input is absent or out of range.
    #[error("invalid {0}")]
    InvalidInput(&'static str),
}

impl Store {
    /// Returns the schema version of this database.
    ///
    /// # Errors
    ///
    /// Returns an error if the database rejects the read.
    pub fn schema_version(&self) -> Result<i64, Error> {
        Ok(self
            .connection
            .pragma_query_value(None, "user_version", |row| row.get(0))?)
    }

    /// Opens a database and applies pending migrations.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be opened or its schema cannot be used.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        // Write-ahead logging lets readers (clients, status, doctor) proceed while a worker
        // writes; the rollback journal would make each block the other.
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "recursive_triggers", true)?;

        let mut store = Self {
            connection,
            child_claim_floor: None,
        };
        store.migrate()?;
        Ok(store)
    }

    /// Opens an existing database for inspection without applying migrations.
    ///
    /// # Errors
    /// Returns an error if the database cannot be opened.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self, Error> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        Ok(Self {
            connection,
            child_claim_floor: None,
        })
    }

    fn write(&mut self) -> Result<Transaction<'_>, Error> {
        Ok(self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }
}

fn require_value(value: &str, field: &'static str) -> Result<(), Error> {
    if value.trim().is_empty() {
        return Err(Error::InvalidInput(field));
    }
    Ok(())
}
