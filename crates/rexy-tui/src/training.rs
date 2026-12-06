use rexy_protocol::{ImprovementCall, TrainingCases, TrainingProfile};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{self, Read as _, Write as _},
    path::{Path, PathBuf},
};

const MAX_EXPORT_BYTES: u64 = 128 * 1024;

pub(crate) enum Command {
    Request(Box<ImprovementCall>),
    Use(i64),
    Export { id: i64, path: PathBuf },
}

pub(crate) fn command(input: &str) -> Result<Command, String> {
    let (verb, rest) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
    let id = |text: &str| {
        text.trim()
            .parse::<i64>()
            .map_err(|_| "Enter a training run number.".to_owned())
    };
    let request = match verb {
        "" => ImprovementCall::TrainingList,
        "review" => ImprovementCall::TrainingStatus { id: id(rest)? },
        "cancel" => ImprovementCall::TrainingCancel { id: id(rest)? },
        "use" => return Ok(Command::Use(id(rest)?)),
        "export" => {
            let (number, path) = rest
                .trim()
                .split_once(char::is_whitespace)
                .ok_or("Use /train export RUN DIRECTORY")?;
            return Ok(Command::Export {
                id: id(number)?,
                path: directory(path)?,
            });
        }
        "import" => {
            let path = directory(rest)?;
            let profile = read::<TrainingProfile>(&path.join("profile.json"))
                .map_err(|error| error.to_string())?;
            let cases = read::<TrainingCases>(&path.join("cases.json"))
                .map_err(|error| error.to_string())?;
            ImprovementCall::TrainingImport { profile, cases }
        }
        _ => ImprovementCall::Train {
            task: input.to_owned(),
        },
    };
    Ok(Command::Request(Box::new(request)))
}

fn directory(path: &str) -> Result<PathBuf, String> {
    if path.trim().is_empty() {
        return Err("Enter a directory for the profile and cases.".into());
    }
    let path = PathBuf::from(path.trim());
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(std::env::current_dir()
            .map_err(|error| error.to_string())?
            .join(path))
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> io::Result<T> {
    let mut buffer = Vec::new();
    File::open(path)?
        .take(MAX_EXPORT_BYTES + 1)
        .read_to_end(&mut buffer)?;
    if u64::try_from(buffer.len()).unwrap_or(u64::MAX) > MAX_EXPORT_BYTES {
        return Err(io::Error::other(
            "The training export exceeds the file limit.",
        ));
    }
    Ok(serde_json::from_slice(&buffer)?)
}

pub(crate) fn export(value: &Value, path: &Path) -> io::Result<()> {
    let profile: TrainingProfile = serde_json::from_value(value["profile"].clone())?;
    let cases: TrainingCases = serde_json::from_value(value["cases"].clone())?;
    let profile = serde_json::to_vec_pretty(&profile)?;
    let cases = serde_json::to_vec_pretty(&cases)?;
    fs::create_dir(path)?;
    for (name, data) in [("profile.json", profile), ("cases.json", cases)] {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path.join(name))?;
        file.write_all(&data)?;
        file.sync_all()?;
    }
    Ok(())
}

fn write_assessment(text: &mut String, assessment: &Value) {
    let outcome = assessment["task_outcome"]["state"]
        .as_str()
        .unwrap_or("no independent task verdict");
    let _ = writeln!(
        text,
        "Last recorded run · {}\nTask: {outcome}",
        assessment["run_status"].as_str().unwrap_or("unknown")
    );
    let _ = writeln!(
        text,
        "Elapsed: {} ms · Model responses: {}",
        assessment["elapsed_ms"], assessment["model_calls"]
    );
    if let Some(first) = assessment["first_applied_edit_ms"].as_i64() {
        let _ = writeln!(text, "First applied edit: {first} ms");
    }
    if let Some(code) = assessment["first_failure"]["code"].as_str() {
        let _ = writeln!(
            text,
            "First failure: {code} (event {})",
            assessment["first_failure"]["sequence"]
        );
    }
    text.push_str("\nTraining runs\n");
}

pub(crate) fn summary(value: &Value) -> Option<String> {
    if let Some(runs) = value["training_runs"].as_array() {
        let mut text = String::new();
        if let Some(assessment) = value.get("session_assessment") {
            write_assessment(&mut text, assessment);
        }
        for run in runs {
            let _ = writeln!(
                text,
                "#{}  {}  ·  {}",
                run["id"],
                run["status"].as_str().unwrap_or_default(),
                run["task"].as_str().unwrap_or_default()
            );
        }
        if runs.is_empty() {
            text.push_str("Describe a task after /train to create a training run.");
        }
        return Some(text);
    }
    let id = value["training"].as_i64()?;
    let mut text = format!(
        "#{}  {}\n{}",
        id,
        value["status"].as_str().unwrap_or_default(),
        value["task"].as_str().unwrap_or_default()
    );
    if let Some(stage) = value["stage"].as_str() {
        let _ = write!(text, "\n\n{stage}");
    }
    if let Some(failure) = value["failure"].as_str() {
        let _ = write!(text, "\n\n{failure}");
    }
    if let Some(cases) = value["report"]["cases"].as_array() {
        for (index, case) in cases.iter().enumerate() {
            let partition = if index == 0 {
                "Development"
            } else {
                "Held-out"
            };
            let _ = write!(
                text,
                "\n\n{partition} · {}",
                case["name"].as_str().unwrap_or_default()
            );
            for lane in ["baseline", "candidate"] {
                let score = &case["comparison"][lane];
                let evidence = &case[format!("{lane}_evidence")];
                let _ = write!(text,
                    "\n  {lane} · Correctness {} · Precision {}/{}\n    {} model calls · {} tool calls · {} tokens · {} ms total · {} ms verification",
                    score["verdict"].as_str().unwrap_or("unknown"), evidence["precision"]["passed"],
                    evidence["precision"]["total"], score["model_calls"], score["tool_actions"],
                    case[format!("{lane}_tokens")], evidence["elapsed_ms"], evidence["verification_ms"]);
                if let Some(records) = evidence["records"].as_array() {
                    for record in records
                        .iter()
                        .filter(|record| record["kind"] == "bend_certificate")
                    {
                        let _ = write!(
                            text,
                            "\n    Observation {}",
                            record["digest"].as_str().unwrap_or_default()
                        );
                    }
                }
            }
        }
        if value["exportable"] == true {
            let _ = write!(text, "\n\nStart a session with /train use {id}\nExport with /train export {id} DIRECTORY");
        } else {
            text.push_str("\n\nExport requires a passing candidate on all cases.");
        }
        if let Some(diff) = value["report"]["diff"]
            .as_str()
            .filter(|diff| !diff.is_empty())
        {
            let _ = write!(text, "\n\nProfile changes\n{diff}");
        }
    }
    Some(text)
}
