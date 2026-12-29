use super::{workspace_identity, History};
use crate::{app::ACTOR, Failure};
use harness_store::Store;
use rusqlite::{params, Connection, OpenFlags, Transaction, TransactionBehavior};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Deserialize)]
struct Visit {
    project: PathBuf,
    session: String,
}

pub(crate) fn delete_conversation(state: &Path, offline: bool) -> Result<(), Failure> {
    let visits = serde_json::from_reader(std::io::stdin().lock().take(1024 * 1024))?;
    delete_visits(state, offline, visits)?;
    println!("true");
    Ok(())
}

// Resolve the registered project within a single connection. Never create a
// database for a missing folder or follow a replaced ledger symlink.
fn database_for(state: &Path, offline: bool, project: &Path) -> Result<PathBuf, Failure> {
    let root = project.canonicalize()?;
    // Foundation shortens /private/var and /private/tmp in URLs on macOS.
    let system_alias = cfg!(target_os = "macos")
        && (project.starts_with("/var") || project.starts_with("/tmp"))
        && root
            .strip_prefix("/private")
            .is_ok_and(|suffix| Path::new("/").join(suffix) == project);
    if root != project && !system_alias {
        return Err("The project location changed".into());
    }
    let history = History {
        root: root.clone(),
        state: state.into(),
        mode: if offline { "offline" } else { "workspace" },
    };
    let source = history
        .sources(Some(&workspace_identity(&root)))?
        .into_iter()
        .find(|source| source.root == root)
        .ok_or("Unknown project")?;
    Ok(source.database)
}

fn connect(database: &Path) -> Result<(Connection, bool), Failure> {
    let edits = database.with_extension("sqlite3-edits");
    for path in [database, edits.as_path()] {
        if !path.symlink_metadata()?.is_file() {
            return Err("Missing conversation storage".into());
        }
    }
    // A background project may still use the previous schema.
    drop(Store::open(database)?);
    let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_secs(2))?;
    db.pragma_update(None, "foreign_keys", true)?;
    db.pragma_update(None, "secure_delete", true)?;
    db.execute(
        "ATTACH DATABASE ?1 AS ledger",
        [edits.to_str().ok_or("Invalid ledger path")?],
    )?;
    // A project without a provider may have no guidance history.
    let pins = database.with_extension("improvements.sqlite3");
    let has_pins = match pins.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => {
            db.execute(
                "ATTACH DATABASE ?1 AS guidance",
                [pins.to_str().ok_or("Invalid guidance path")?],
            )?;
            true
        }
        Ok(_) => return Err("Invalid guidance storage".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    Ok((db, has_pins))
}

fn delete_visits(state: &Path, offline: bool, visits: Vec<Visit>) -> Result<(), Failure> {
    if visits.is_empty() {
        return Err("No conversation selected".into());
    }
    let mut groups = BTreeMap::<PathBuf, Vec<String>>::new();
    for visit in visits {
        let path = database_for(state, offline, &visit.project)?;
        groups.entry(path).or_default().push(visit.session);
    }

    // Acquire projects in a fixed order. Validate and stage every visit
    // before committing any of them. A refusal rolls back all staged work.
    let mut stores = groups
        .keys()
        .map(|path| connect(path))
        .collect::<Result<Vec<_>, _>>()?;
    let mut writes = Vec::new();
    for ((db, has_pins), sessions) in stores.iter_mut().zip(groups.values()) {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for session in sessions {
            remove_visit(&tx, session)?;
            if *has_pins {
                tx.execute(
                    "DELETE FROM guidance.session_revisions WHERE session=?1",
                    [session],
                )?;
            }
        }
        writes.push(tx);
    }
    for tx in writes {
        tx.commit()?;
    }
    Ok(())
}

fn remove_visit(tx: &Transaction<'_>, session: &str) -> Result<(), Failure> {
    let allowed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions s JOIN session_preferences p ON p.session_id=s.id
          WHERE s.id=?1 AND s.owner=?2 AND p.name='rexy.workspace_mode'
            AND p.value IN ('plan','review','edit_files'))
          AND NOT EXISTS(SELECT 1 FROM ledger.edits WHERE session=?1 AND state='applying')",
        params![session, ACTOR],
        |row| row.get(0),
    )?;
    if !allowed {
        return Err("Conversation unavailable for deletion".into());
    }
    tx.execute(
        "INSERT INTO conversation_deletion(session_id,owner) VALUES(?1,?2)",
        params![session, ACTOR],
    )?;
    tx.execute(
        "DELETE FROM ledger.edit_git WHERE edit IN (SELECT id FROM ledger.edits WHERE session=?1)",
        [session],
    )?;
    tx.execute("DELETE FROM ledger.edit_review_base WHERE edit IN (SELECT id FROM ledger.edits WHERE session=?1)", [session])?;
    tx.execute("DELETE FROM ledger.edits WHERE session=?1", [session])?;
    Ok(())
}
