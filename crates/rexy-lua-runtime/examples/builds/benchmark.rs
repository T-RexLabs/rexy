//! Compare the actual proposal and result text across two fresh sessions.
use super::{program_call, run, Error, TurnProposal};
use serde_json::{json, Value};

struct Exchange {
    call: String,
    result: String,
}

impl Exchange {
    fn measure(rows: &Value, proposal: TurnProposal) -> Result<Self, Error> {
        Ok(Self {
            call: serde_json::to_string(&proposal)?,
            result: run(rows.clone(), proposal)?,
        })
    }

    fn bytes(&self) -> usize {
        self.call.len() + self.result.len()
    }
}

pub(super) fn compare(payloads: bool) -> Result<(), Error> {
    for count in [1, 10, 100, 300] {
        let rows = Value::Array((0..count).map(|i| json!({
            "name":format!("build-{i}"),
            "passed":i % 10 != 0,
            "log":format!("private detail: runner {} compiled module {i} and uploaded its test report", i % 4)
        })).collect());
        let direct = Exchange::measure(
            &rows,
            TurnProposal {
                name: "builds.list".into(),
                arguments: json!({}),
            },
        )?;
        let lua = Exchange::measure(&rows, program_call())?;
        let full: Value = serde_json::from_str(&direct.result)?;
        assert_eq!(full, rows);
        let expected: Vec<_> = full
            .as_array()
            .ok_or("expected builds")?
            .iter()
            .filter(|row| row["passed"] == false)
            .map(|row| &row["name"])
            .collect();
        let selected: Value = serde_json::from_str(&lua.result)?;
        assert_eq!(selected["result"], json!(expected));
        assert_eq!(selected["reads"].as_array().map(Vec::len), Some(1));

        if count == 1 {
            assert!(direct.bytes() < lua.bytes());
        } else if count >= 100 {
            assert!(lua.bytes() < direct.bytes());
        }
        let mut sample =
            json!({"rows":count, "direct_bytes":direct.bytes(), "lua_bytes":lua.bytes()});
        if payloads {
            sample["direct"] = json!([direct.call, direct.result]);
            sample["lua"] = json!([lua.call, lua.result]);
        }
        println!("{sample}");
    }
    Ok(())
}
