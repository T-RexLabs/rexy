$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$previousBundle = $env:REXY_WINDOWS_SANDBOX_DIR
$previousRequirement = $env:REXY_REQUIRE_SANDBOX
$previousServer = $env:REXY_TEST_SERVER

Push-Location $repo
try {
    $metadata = & cargo metadata --locked --no-deps --format-version 1
    if ($LASTEXITCODE -ne 0) { throw 'Could not find the Cargo target directory.' }
    $target = ($metadata | ConvertFrom-Json).target_directory
    $debug = Join-Path $target 'debug'
    $env:REXY_WINDOWS_SANDBOX_DIR = Join-Path $debug 'rexy-windows-sandbox'
    $env:REXY_TEST_SERVER = Join-Path $debug 'rexy-server.exe'
    $env:REXY_REQUIRE_SANDBOX = '1'

    & (Join-Path $PSScriptRoot 'build-windows-sandbox.ps1') -OutputDirectory $env:REXY_WINDOWS_SANDBOX_DIR
    & cargo build --locked -p rexy-server -p rexy-tui
    if ($LASTEXITCODE -ne 0) { throw 'The Rexy build failed.' }

    & $env:REXY_TEST_SERVER --sandbox-check
    if ($LASTEXITCODE -ne 0) { throw 'Native Windows sandbox qualification failed.' }

    & cargo test --locked -p rexy-server --test stdio windows_approval_runs_a_staged_executable -- --exact
    if ($LASTEXITCODE -ne 0) { throw 'The Windows command approval test failed.' }

    & cargo test --locked -p rexy-server --test broker -- --include-ignored
    if ($LASTEXITCODE -ne 0) { throw 'The Windows broker test failed.' }

    & cargo test --locked -p rexy-tui
    if ($LASTEXITCODE -ne 0) { throw 'The Rexy terminal client tests failed.' }
} finally {
    $env:REXY_WINDOWS_SANDBOX_DIR = $previousBundle
    $env:REXY_REQUIRE_SANDBOX = $previousRequirement
    $env:REXY_TEST_SERVER = $previousServer
    Pop-Location
}
