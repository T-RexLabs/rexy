//! Run the isolated Lua helper shipped with the terminal server.
fn main() -> std::process::ExitCode {
    rexy_lua_runtime::runner_main()
}
