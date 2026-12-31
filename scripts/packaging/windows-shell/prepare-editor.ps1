# Associate the installer copy with the external package. The portable build
# remains unchanged and winit continues to set DPI awareness at startup.
param([Parameter(Mandatory)] $Identity)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../../..").Path
$output = "$root\target\windows-shell"
$editor = "$output\fragile-notepad.exe"
$source = "$output\editor.manifest"
$extracted = "$output\embedded.manifest"
$mt = $Identity.ManifestTool
if (!(Test-Path -LiteralPath $mt -PathType Leaf)) { throw "Missing Windows SDK manifest tool: $mt" }

$manifest = [xml]@'
<?xml version="1.0" encoding="utf-8"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="0.0.0.0" name="FragileNotepad" />
  <msix xmlns="urn:schemas-microsoft-com:msix.v1" />
</assembly>
'@
$msix = $manifest.assembly.msix
$msix.SetAttribute('packageName', $Identity.Name)
$msix.SetAttribute('publisher', $Identity.Publisher)
$msix.SetAttribute('applicationId', $Identity.ApplicationId)
$manifest.Save($source)

Copy-Item -LiteralPath "$root\target\release\fragile-notepad.exe" -Destination $editor -Force
& $mt -nologo -manifest $source "-outputresource:$editor;#1" | Out-Host
if ($LASTEXITCODE) { throw "Could not embed the editor manifest ($LASTEXITCODE)." }
& $mt -nologo "-inputresource:$editor;#1" "-out:$extracted" | Out-Host
if ($LASTEXITCODE) { throw "Could not read the embedded editor manifest ($LASTEXITCODE)." }
$actual = [xml]::new()
$actual.XmlResolver = $null
$actual.Load($extracted)
$association = $actual.assembly.msix
if ($association.NamespaceURI -cne $msix.NamespaceURI -or
    $association.packageName -cne $Identity.Name -or
    $association.publisher -cne $Identity.Publisher -or
    $association.applicationId -cne $Identity.ApplicationId) {
    throw 'The embedded editor identity differs from the Explorer package.'
}
$hash = (Get-FileHash -LiteralPath $editor -Algorithm SHA256).Hash
[IO.File]::WriteAllText("$output\editor.sha256", $hash)
$editor
