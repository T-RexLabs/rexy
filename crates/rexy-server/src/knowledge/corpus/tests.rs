use super::*;
use std::fs;

type Failure = Box<dyn std::error::Error>;

#[test]
fn literal_shortcut_precedes_separated_terms() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("docs"))?;
    fs::write(
        root.path().join("docs/keys.md"),
        "Ctrl+x s\n\nUse Ctrl+S to save the current selection.\n\nS after Ctrl\n",
    )?;
    let workspace = Workspace::open(root.path())?;
    let result = search(&workspace, "\"ctrl\" AND \"s\"", "ctrl+s", &|| false)?;
    let hits = result["citations"].as_array().ok_or("missing citations")?;
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[0]["first"], 3);
    assert_eq!(result["incomplete"], false);
    Ok(())
}

#[test]
fn last_file_cannot_overrun_remaining_byte_budget() -> Result<(), Failure> {
    let mut index = Index::new()?;
    index.bytes = MAX_SOURCE_BYTES - 4;
    index.add("docs/large.md", "12345", &|| false)?;
    assert!(index.incomplete);
    assert_eq!(index.passages, 0);
    assert_eq!(index.bytes, MAX_SOURCE_BYTES - 4);
    index.add("docs/fits.md", "1234", &|| false)?;
    assert_eq!(index.passages, 1);
    assert_eq!(index.bytes, MAX_SOURCE_BYTES);
    Ok(())
}

#[test]
fn tiny_paragraphs_flag_incomplete_only_after_passage_cap() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let workspace = Workspace::open(root.path())?;
    let path = root.path().join("README.md");
    let mut text = "entry\n\n".repeat(MAX_PASSAGES);
    fs::write(&path, &text)?;
    let complete = search(&workspace, "entry", "entry", &|| false)?;
    assert_eq!(complete["incomplete"], false);
    assert_eq!(complete["truncated"], true);
    text.push_str("omitted");
    fs::write(path, text)?;
    let partial = search(&workspace, "omitted", "omitted", &|| false)?;
    assert_eq!(partial["citations"], json!([]));
    assert_eq!(partial["incomplete"], true);
    assert_eq!(partial["truncated"], false);
    Ok(())
}
