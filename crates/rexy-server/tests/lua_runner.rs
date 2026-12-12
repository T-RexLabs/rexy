//! Isolation checks for the restricted Lua runner process.

use rexy_server::lua_runner::{Access, Capabilities, Failure, Report, Request, Runner, SCHEMA};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Recorded {
    calls: Vec<(String, Value)>,
}

impl Capabilities for Recorded {
    fn call(&mut self, capability: &str, argument: &Value) -> Result<Value, &'static str> {
        self.calls.push((capability.to_owned(), argument.clone()));
        Ok(json!({"text": "hello"}))
    }
}

/// Runs every check inside the platform sandbox when this host provides one.
fn runner() -> Runner {
    Runner::confined(PathBuf::from(env!("CARGO_BIN_EXE_rexy-lua-runner")))
}

fn request(source: &str) -> Request {
    Request {
        schema: SCHEMA,
        name: "plugin.lua".into(),
        source: source.into(),
        function: vec!["run".into()],
        argument: json!({"path": "README.md"}),
    }
}

fn run_with(source: &str, granted: &[&str], deadline: Duration) -> (Report, Recorded) {
    let granted: Vec<String> = granted.iter().map(|name| (*name).to_owned()).collect();
    let mut capabilities = Recorded::default();
    let report = runner().run(
        &request(source),
        &mut Access {
            granted: &granted,
            capabilities: &mut capabilities,
            deadline: Instant::now() + deadline,
            cancelled: &|| false,
        },
    );
    (report, capabilities)
}

fn run(source: &str) -> Report {
    run_with(source, &[], Duration::from_secs(10)).0
}

/// Returns the Lua error text, or nothing when the run did not fail in Lua.
fn script_error(report: &Report) -> &str {
    match &report.outcome {
        Err(Failure::Script(error)) => error,
        _ => "",
    }
}

#[test]
fn returns_the_value_of_the_selected_function() {
    let report = run(
        "return { run = function(input) return { path = input.path, api = rexy.api_version } end }",
    );
    assert_eq!(report.outcome, Ok(json!({"path": "README.md", "api": 1})));
    assert!(report.denied.is_empty());
}

#[test]
fn denies_direct_file_process_network_and_native_module_access() {
    for (action, source) in [
        (
            "file",
            "return { run = function() return io.open('/etc/hosts') end }",
        ),
        (
            "process",
            "return { run = function() return os.execute('true') end }",
        ),
        (
            "environment",
            "return { run = function() return os.getenv('HOME') end }",
        ),
        (
            "native module",
            "return { run = function() return require('socket') end }",
        ),
        (
            "package path",
            "return { run = function() return package.loadlib('x', 'y') end }",
        ),
        (
            "code loading",
            "return { run = function() return load('return 1')() end }",
        ),
        (
            "file loading",
            "return { run = function() return dofile('/etc/hosts') end }",
        ),
        (
            "debug access",
            "return { run = function() return debug.getregistry() end }",
        ),
    ] {
        let report = run(source);
        let error = script_error(&report);
        assert!(error.contains("nil"), "{action} was not denied: {report:?}");
    }
}

#[test]
fn answers_only_granted_capabilities() {
    let source = "return { run = function(input) return rexy.call('workspace.read', { path = input.path }) end }";
    let (report, capabilities) = run_with(source, &["workspace.read"], Duration::from_secs(10));
    assert_eq!(report.outcome, Ok(json!({"text": "hello"})));
    assert_eq!(
        capabilities.calls,
        vec![("workspace.read".to_owned(), json!({"path": "README.md"}))]
    );

    let (report, capabilities) = run_with(source, &["workspace.list"], Duration::from_secs(10));
    assert!(
        script_error(&report).contains("capability_not_granted"),
        "{report:?}"
    );
    assert_eq!(report.denied, vec!["workspace.read".to_owned()]);
    assert!(capabilities.calls.is_empty());
}

#[test]
fn stops_runaway_code_and_memory() {
    let report = run("return { run = function() while true do end end }");
    assert!(
        script_error(&report).contains("instruction limit"),
        "{report:?}"
    );

    let report = run("return { run = function() return string.rep('x', 64 * 1024 * 1024) end }");
    assert!(script_error(&report).contains("memory"), "{report:?}");
}

#[test]
fn kills_a_runner_that_passes_its_deadline() {
    // Pattern matching runs inside one VM instruction, so only the host deadline stops it.
    let source = "return { run = function() return string.rep('a', 200000):find('.-b') end }";
    let started = Instant::now();
    let (report, _) = run_with(source, &[], Duration::from_millis(300));
    assert_eq!(report.outcome, Err(Failure::Deadline));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn stops_when_the_caller_cancels() {
    let mut capabilities = Recorded::default();
    let report = runner().run(
        &request("return { run = function() return 1 end }"),
        &mut Access {
            granted: &[],
            capabilities: &mut capabilities,
            deadline: Instant::now() + Duration::from_secs(10),
            cancelled: &|| true,
        },
    );
    assert_eq!(report.outcome, Err(Failure::Cancelled));
}

#[test]
fn limits_output_size() {
    let report = run("return { run = function() return string.rep('x', 1024 * 1024) end }");
    assert_eq!(report.outcome, Err(Failure::OutputLimit));
}

#[test]
fn uses_the_platform_sandbox_where_it_is_required() {
    // macOS always has Seatbelt. Linux CI sets the variable where Bubblewrap is installed.
    if cfg!(target_os = "macos") || std::env::var_os("REXY_TEST_LUA_CONFINEMENT").is_some() {
        assert!(runner().sandboxed());
    }
}

#[test]
fn reports_a_missing_entry_point() {
    let report = run("return {}");
    assert!(
        script_error(&report).contains("not a function"),
        "{report:?}"
    );
}

#[test]
fn shared_values_are_bounded_before_json_conversion() {
    let source = "return {run=function() local t=string.rep('x', 8192)
        for i=1,10 do t={t,t} end return t end}";
    assert!(script_error(&run(source)).contains("expansion limit"));
}
