use crate::{auth::OWNER, data, Result};
use harness_store::Store;
use rusqlite::Connection;
use serde::Serialize;

#[derive(Serialize)]
pub struct Discussion {
    key: String,
    title: String,
    status: String,
}

pub fn recent(db: &Connection, store: &Store, limit: usize) -> Result<Vec<Discussion>> {
    let mut entries = Vec::new();
    for session in store.session_details(OWNER)? {
        let Some(job) = data::job(db, &session.id)? else {
            continue;
        };
        if !visible(job.is_discussion(), store.session_has_run(&session.id)?) {
            continue;
        }
        let title = job
            .plan
            .as_ref()
            .and_then(|plan| plan.request.clone())
            .or_else(|| match job.capability.as_str() {
                "chat.respond" | crate::brief::PREPARE => session
                    .preview
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
                crate::workflows::PROPOSE => crate::workflows::title(db, &job.key).ok().flatten(),
                _ => None,
            })
            .unwrap_or(job.title);
        entries.push(Discussion {
            key: job.key,
            title: excerpt(&title),
            status: job.status,
        });
        if entries.len() >= limit {
            break;
        }
    }
    Ok(entries)
}

fn visible(discussion: bool, started: bool) -> bool {
    discussion && started
}

fn excerpt(title: &str) -> String {
    let clean = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut characters = clean.chars();
    let mut excerpt: String = characters.by_ref().take(96).collect();
    if characters.next().is_some() {
        excerpt.push('…');
    }
    excerpt
}

#[cfg(test)]
mod tests {
    use super::{excerpt, visible};

    #[test]
    fn titles_collapse_whitespace_and_can_trim_unicode() {
        assert_eq!(excerpt("A\n  name\twith spaces"), "A name with spaces");
        assert_eq!(excerpt(&"å".repeat(97)), format!("{}…", "å".repeat(96)));
    }

    #[test]
    fn home_requires_a_discussion_with_a_started_run() -> crate::Result<()> {
        let cases = [
            (false, false, false),
            (false, true, false),
            (true, false, false),
            (true, true, true),
        ];
        for (discussion, started, expected) in cases {
            assert_eq!(visible(discussion, started), expected);
            if let Some(oracle) = std::env::var_os("REXY_DISCUSSION_ORACLE") {
                let output = std::process::Command::new(oracle)
                    .args([discussion.to_string(), started.to_string()])
                    .output()?;
                assert!(output.status.success());
                assert_eq!(
                    std::str::from_utf8(&output.stdout)?.trim(),
                    expected.to_string()
                );
            }
        }
        Ok(())
    }
}
