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

fn run_program(source: &str) -> Report {
    program_request(source, rexy_server::lua_runner::PROGRAM_SCHEMA, Value::Null)
}

fn program_request(source: &str, schema: u32, argument: Value) -> Report {
    let mut capabilities = Recorded::default();
    let report = runner().run(
        &Request {
            schema,
            name: "program.lua".into(),
            source: source.into(),
            function: vec![],
            argument,
        },
        &mut Access {
            granted: &[],
            capabilities: &mut capabilities,
            deadline: Instant::now() + Duration::from_secs(10),
            cancelled: &|| false,
        },
    );
    assert!(report.denied.is_empty());
    assert!(capabilities.calls.is_empty());
    report
}

#[test]
fn regex_matches_inside_the_program_without_host_calls() {
    let report = run_program(
        r"
        local r = rexy.regex
        assert(r.captures('absent', 'abc') == nil)
        for i=1,20 do assert(r.is_match('(?i)error|warn', 'ERROR')) end
        return {r.captures('(a)?(b)', 'b'), r.find_all('[0-9]+', 'a11b22'),
                r.find_all('missing', 'abc'), r.find_all('', 'å')}
    ",
    );
    assert_eq!(
        report.outcome,
        Ok(json!([["b", null, "b"], ["11", "22"], [], ["", ""]]))
    );
    assert_eq!(
        run("return {run=function() return rexy.regex == nil end}").outcome,
        Ok(json!(true))
    );
}

#[test]
fn regex_rejects_bad_patterns_without_exposing_text() {
    use rexy_server::lua_runner::ProgramError;
    for pattern in ["(private", "a{9999999}", "(?=x)"] {
        let report = run_program(&format!(
            "return rexy.regex.is_match('{pattern}', 'private')"
        ));
        assert!(
            matches!(
                report.outcome,
                Err(Failure::Program(ProgramError::InvalidRegex, _))
            ),
            "{report:?}"
        );
    }
    assert!(matches!(
        run_program(r"return rexy.regex.find_all('.', string.char(255))").outcome,
        Err(Failure::Program(ProgramError::InvalidValue, _))
    ));
}

#[test]
fn regex_limits_are_shared_and_reset_for_each_program() {
    use rexy_server::lua_runner::ProgramError;
    for source in [
        "return rexy.regex.is_match(string.rep('x',1025), '')",
        "for i=1,17 do rexy.regex.is_match(tostring(i),'') end return true",
        "for i=1,4097 do rexy.regex.is_match('a','') end return true",
        "local s=string.rep('x',1048576) for i=1,3 do rexy.regex.is_match('a',s) end return true",
        "rexy.regex.find_all('',string.rep('x',999)) return rexy.regex.captures('a','a')",
        "return rexy.regex.captures('(.+)',string.rep('a',8193))",
    ] {
        let report = run_program(source);
        assert!(
            matches!(
                report.outcome,
                Err(Failure::Program(ProgramError::RegexLimit, _))
            ),
            "{source}: {report:?}"
        );
    }
    assert_eq!(
        run_program("return #rexy.regex.find_all('',string.rep('x',999))").outcome,
        Ok(json!(1000))
    );
}

#[test]
fn the_child_checks_custom_limits_and_resets_them_on_exit() {
    use rexy_server::lua_runner::{ProgramError, LIMITED_PROGRAM_SCHEMA};
    let source = "local n=0 for i=1,100000 do n=n+1 end return n";
    let resources = json!({"cpu_seconds":3, "memory_bytes":16_777_216, "instructions":500_000});
    let raised = program_request(source, LIMITED_PROGRAM_SCHEMA, resources.clone());
    assert_eq!(raised.outcome, Ok(json!(100_000)));
    assert!(matches!(
        run_program(source).outcome,
        Err(Failure::Program(ProgramError::Instructions, _))
    ));
    for (field, value) in [
        ("memory_bytes", 0),
        ("cpu_seconds", 11),
        ("instructions", 999),
    ] {
        let mut invalid = resources.clone();
        invalid[field] = json!(value);
        let report = program_request("return true", LIMITED_PROGRAM_SCHEMA, invalid);
        assert!(
            matches!(report.outcome, Err(Failure::Script(_))),
            "{field}: {report:?}"
        );
    }
}
