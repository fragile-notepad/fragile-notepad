# Package the existing x64 release editor with the optional Explorer command.
[CmdletBinding()]
param(
    [string] $MakeAppx,
    [string] $OutputDir = "$PSScriptRoot/../../dist"
)

$ErrorActionPreference = 'Stop'
if ($MakeAppx) { $MakeAppx = (Resolve-Path -LiteralPath $MakeAppx).Path }
$OutputDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDir)
$previousFlags = $env:RUSTFLAGS
Push-Location "$PSScriptRoot/../.."
try {
    $identity = & ./scripts/packaging/windows-shell/build-identity.ps1 -MakeAppx $MakeAppx
    $editor = & ./scripts/packaging/windows-shell/prepare-editor.ps1 -Identity $identity
    # CPack looks for the notices beside the prepared executable.
    Copy-Item -LiteralPath target/release/FONT-NOTICES.txt -Destination target/windows-shell -Force

    $env:RUSTFLAGS = '-C target-feature=+crt-static'
    # Build in order. The deployment tool embeds the DLL and unsigned MSIX.
    foreach ($component in 'windows-shell', 'windows-shell-deployment') {
        cargo build --release --locked -j 1 --manifest-path "components/$component/Cargo.toml" --target-dir target/windows-shell
        if ($LASTEXITCODE) { throw "Failed to build $component." }
    }

    cmake -S scripts/packaging -B target/installer/windows "-DFRAGILE_BINARY:FILEPATH=$editor"
    if ($LASTEXITCODE) { throw 'Windows installer configuration failed' }
    cpack --config target/installer/windows/CPackConfig.cmake -B $OutputDir
    if ($LASTEXITCODE) { throw 'Windows installer build failed' }
} finally {
    $env:RUSTFLAGS = $previousFlags
    Pop-Location
}
