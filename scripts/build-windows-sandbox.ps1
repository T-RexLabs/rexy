param([string] $OutputDirectory)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$sources = Join-Path $repo 'terminal\rexy-server\native\windows'
if (-not $OutputDirectory) {
    $OutputDirectory = Join-Path $repo 'target\debug\rexy-windows-sandbox'
}
$output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
$working = Join-Path $output ('.build.' + [Guid]::NewGuid().ToString('N'))
$null = Get-Command cl.exe
$null = New-Item -ItemType Directory -Path $working -Force
Push-Location $working
try {
    & cl.exe /nologo /std:c11 /W4 /WX /O2 /guard:cf /DUNICODE /D_UNICODE `
        (Join-Path $sources 'launcher.c') (Join-Path $sources 'isolation.c') (Join-Path $sources 'account.c') `
        /Fe:launcher.exe /link /GUARD:CF bcrypt.lib advapi32.lib userenv.lib ws2_32.lib
    if ($LASTEXITCODE -ne 0) { throw 'The Windows sandbox launcher build failed.' }
    Move-Item -LiteralPath 'launcher.exe' -Destination (Join-Path $output 'launcher.exe') -Force
    Write-Output "Windows sandbox launcher built in $output"
} finally {
    Pop-Location
    Remove-Item -LiteralPath $working -Recurse -Force
}
