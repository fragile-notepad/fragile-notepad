param(
    [Parameter(Mandatory = $true)]
    [string] $Installer,
    [ValidateSet('CurrentUser', 'AllUsers')]
    [string[]] $Scope = @('CurrentUser', 'AllUsers'),
    [switch] $CheckBuild
)
$ErrorActionPreference = 'Stop'
$setup = (Resolve-Path -LiteralPath $Installer).Path

if ($CheckBuild) {
    # NSIS can rename files during extraction. Compare each binary to Cargo's
    # output by content so this check covers the optional tool without running it.
    $build = (Resolve-Path -LiteralPath "$PSScriptRoot/../../target/windows-shell").Path
    $inputs = Get-Item -LiteralPath "$build\fragile-notepad.exe",
        "$build\release\fragile_notepad_shell.dll", "$build\release\fragile-shell-deploy.exe"
    $sevenZip = Join-Path $env:ProgramFiles '7-Zip\7z.exe'
    if (!(Test-Path -LiteralPath $sevenZip)) { $sevenZip = (Get-Command 7z.exe).Source }
    $stage = Join-Path ([IO.Path]::GetTempPath()) "FragileSetup-$([Guid]::NewGuid())"
    New-Item -ItemType Directory -Path $stage -ErrorAction Stop | Out-Null
    try {
        & $sevenZip x -y "-o$stage" $setup
        if ($LASTEXITCODE) { throw 'Cannot inspect the NSIS installer with 7-Zip.' }
        $files = Get-ChildItem -LiteralPath $stage -Recurse -Force -File
        if ($files.Extension -match '^\.(pfx|p12|pvk|pem|key|snk)$') {
            throw 'Unexpected key or certificate file in the installer.'
        }
        $sizes = $inputs | ForEach-Object { $_.Length }
        $hashes = $files | Where-Object Length -In $sizes |
            ForEach-Object { (Get-FileHash -LiteralPath $_.FullName).Hash }
        foreach ($file in $inputs) {
            if ((Get-FileHash -LiteralPath $file.FullName).Hash -notin $hashes) {
                throw "Installer does not contain the expected $($file.Name)."
            }
        }
    } finally {
        if ((Resolve-Path -LiteralPath $stage).Path -eq $stage) {
            Remove-Item -LiteralPath $stage -Force -Recurse
        }
    }
}

$clsid = '{90D3A9D8-913C-4EA4-AB25-0E0F68C08978}'
$source = [xml](Get-Content -LiteralPath "$PSScriptRoot/../../components/windows-shell/AppxManifest.xml" -Raw)
$identity = $source.Package.Identity

function Assert-NoIdentity {
    if (Get-AppxPackage -Name $identity.Name -AllUsers:($Scope -contains 'AllUsers')) {
        throw 'Unexpected Explorer identity package. Run this check on a clean machine.'
    }
    $stores = 'Cert:\LocalMachine\TrustedPeople', 'Cert:\CurrentUser\TrustedPeople', 'Cert:\LocalMachine\Root'
    if (Get-ChildItem -LiteralPath $stores | Where-Object Subject -EQ $identity.Publisher) {
        throw 'Unexpected Explorer certificate. Run this check on a clean machine.'
    }
}

function Assert-Absent([string[]] $Paths, [string] $Message) {
    foreach ($path in $Paths) {
        if (Test-Path -LiteralPath $path) { throw "$Message ($path)" }
    }
}

function Invoke-Setup([string] $File, [string[]] $Arguments) {
    $process = Start-Process -FilePath $File -ArgumentList $Arguments -WindowStyle Hidden -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "$File failed with exit code $($process.ExitCode)" }
    Assert-NoIdentity
}

function Test-Installation([string] $Mode) {
    if ($Mode -eq 'CurrentUser') {
        $root = 'HKCU:\Software'
        $setupRoot = $root
        $programs = [Environment]::GetFolderPath('Programs')
    } else {
        $root = 'HKLM:\Software'
        $setupRoot = "$root\WOW6432Node"
        $programs = [Environment]::GetFolderPath('CommonPrograms')
    }
    $uninstallKey = "$setupRoot\Microsoft\Windows\CurrentVersion\Uninstall\Fragile Notepad"
    $appKey = "$setupRoot\Fragile Notepad authors\Fragile Notepad"
    $verb = "$root\Classes\*\shell\FragileNotepad.Edit"
    $class = "$root\Classes\CLSID\$clsid"
    $rust = "$root\Classes\FragileNotepad.rust"
    $shortcut = "$programs\Fragile Notepad\Fragile Notepad.lnk"
    $entries = @($appKey, $uninstallKey, $shortcut, $rust, $class, $verb)
    Assert-Absent $entries 'Existing installation. Use a clean test machine.'
    $destination = Join-Path ([IO.Path]::GetTempPath()) "Fragile Notepad $Mode $PID"
    Assert-Absent $destination 'Existing test directory'
    $dll = "$destination\fragile_notepad_shell.dll"
    $modernFiles = @("$destination\$($identity.Name).msix", "$destination\Assets",
        "$destination\fragile-shell-deploy.exe", "$destination\shell-state.json")
    $menu = @($verb, $class, $dll) + $modernFiles
    $uninstaller = "$destination\Uninstall.exe"
    $arguments = @('/S', "/$Mode")
    try {
        if ($Mode -eq 'CurrentUser') {
            # Silent setup defaults to this account without the Explorer command.
            Invoke-Setup $setup @('/S', "/D=$destination")
            Assert-Absent $menu 'Unexpected Explorer component on first install'
            Invoke-Setup $setup ($arguments + '/Shell=1')
        } else {
            # Do not authorize changes to the CI machine's certificate store.
            Invoke-Setup $setup ($arguments + "/D=$destination")
            Assert-Absent $menu 'Unexpected Explorer component on first install'
        }
        # Updating without overrides should preserve both the folder and the command.
        Invoke-Setup $setup $arguments
        python "$PSScriptRoot/../check_package.py" --executable "$destination\fragile-notepad.exe"
        if ($LASTEXITCODE -ne 0) { throw 'Installed editor failed to start' }
        if (!(Test-Path -LiteralPath $shortcut)) { throw "Missing $Mode Start menu shortcut" }
        if ((Get-ItemProperty -LiteralPath $uninstallKey).InstallLocation -ne $destination) {
            throw "Wrong $Mode uninstall entry"
        }
        $icon = "$destination\file-type-icons\rust.ico"
        if (!(Test-Path -LiteralPath $icon) -or
            (Get-Item -LiteralPath "$rust\DefaultIcon").GetValue('') -ne ('"{0}",0' -f $icon)) {
            throw "Missing $Mode document icon or registration"
        }
        if ($Mode -eq 'CurrentUser') {
            Assert-Absent $modernFiles 'Unexpected machine component in a per-user installation'
            if (!(Test-Path -LiteralPath $dll) -or
                (Get-ItemProperty -LiteralPath $verb).ExplorerCommandHandler -ne $clsid -or
                (Get-Item -LiteralPath "$class\InprocServer32").GetValue('') -ne $dll) {
                throw 'Missing classic Explorer command'
            }
            Invoke-Setup $setup ($arguments + '/Shell=0')
            Assert-Absent $menu 'Deselecting Explorer left part of the component installed'
        } else {
            Assert-Absent $menu 'Updating the editor enabled Explorer integration'
        }
    } finally {
        if (Test-Path -LiteralPath $uninstaller) {
            Invoke-Setup $uninstaller @('/S', "_?=$destination")
        }
    }
    Assert-Absent ($entries + @($dll, "$destination\fragile-notepad.exe")) 'Uninstall left files or settings'
    # _?= waits for the real uninstaller, which cannot remove its running image.
    Remove-Item -LiteralPath $uninstaller
    [IO.Directory]::Delete($destination)
    Write-Host "$Mode install and uninstall passed"
}

Assert-NoIdentity
foreach ($mode in $Scope) {
    Test-Installation $mode
}
