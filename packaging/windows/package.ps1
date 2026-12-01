#Requires -Version 7.2
<#
.SYNOPSIS
  Builds the Windows release files from already-built exes:
    dist\superimage-<Version>-windows-x64.msi
    dist\superimage-<Version>-windows-x64-portable.zip

.DESCRIPTION
  Run from anywhere; paths are relative to the repository root. Build first:
    cargo build --release --locked -p superimage -p superimage-cli
  Needs the WiX .NET tool on PATH (dotnet tool install --global wix --version <x.y.z>). WiX v7 and
  later refuse to run until their OSMF EULA is accepted (error WIX7015); that is the maintainer's
  decision, made once per machine with `wix eula accept wix7`, not something this script does.

.PARAMETER Version
  The release version from Cargo.toml, e.g. 1.2.3 or 1.3.0-rc.1. File names use it verbatim; the
  MSI gets the numeric part (1.3.0), because Windows Installer versions are numbers only.

.EXAMPLE
  pwsh packaging/windows/package.ps1 -Version 1.2.3
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Version,
    [string] $BinDir = 'target\release',
    [string] $OutDir = 'dist',
    [switch] $SkipMsi
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$Exes = 'superimage.exe', 'superimage-cli.exe'

# Runs a native command and throws on a non-zero exit code. A plain function on purpose: an
# advanced one (with [Parameter()]) would take wix's `-o` as its own -OutVariable.
function Invoke-Native {
    $exe, $rest = $args
    & $exe @rest
    if ($LASTEXITCODE -ne 0) { throw "$exe $($rest -join ' ') failed with exit code $LASTEXITCODE" }
}

# Windows Installer: ProductVersion is major.minor.build with at most 255.255.65535, and only those
# three fields are compared on upgrade. A pre-release suffix cannot be expressed, so it is dropped.
function Get-MsiVersion([string] $SemVer) {
    if ($SemVer -notmatch '^(\d+)\.(\d+)\.(\d+)(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$') {
        throw "Version '$SemVer' is not major.minor.patch[-pre][+build]"
    }
    $major, $minor, $patch = [int]$Matches[1], [int]$Matches[2], [int]$Matches[3]
    if ($major -gt 255 -or $minor -gt 255 -or $patch -gt 65535) {
        throw "Version '$SemVer' does not fit an MSI version (max 255.255.65535)"
    }
    "$major.$minor.$patch"
}

# Plain text to a minimal RTF document for the licence page. The text is wrapped at 70-odd
# columns for a terminal; the page's box is narrower, so each paragraph (lines up to a blank
# line) is joined into one line and the box wraps it, in the dialogs' own typeface.
function ConvertTo-Rtf([string] $Text) {
    $paragraphs = $Text.Replace("`r`n", "`n").Trim() -split '\n[ \t]*\n' | ForEach-Object {
        (($_ -split '\n' | ForEach-Object { $_.Trim() }) -join ' ') -replace ' {2,}', ' '
    }
    $escaped = ($paragraphs -join "`n").Replace('\', '\\').Replace('{', '\{').Replace('}', '\}')
    $escaped = [regex]::Replace($escaped, '[^\x00-\x7F]', {
            param($m) $code = [int][char]$m.Value; if ($code -gt 32767) { $code -= 65536 }; '\u{0}?' -f $code
        })
    $escaped = $escaped.Replace("`n", "\par\par`r`n")
    "{\rtf1\ansi\ansicpg1252\deff0{\fonttbl{\f0\fswiss Segoe UI;}}\f0\fs16`r`n$escaped\par}"
}

Push-Location $Root
try {
    $msiVersion = Get-MsiVersion $Version
    $bin = (Resolve-Path $BinDir).Path
    foreach ($exe in $Exes) {
        if (-not (Test-Path (Join-Path $bin $exe))) { throw "Missing $BinDir\$exe; run cargo build --release first" }
    }
    $icon = Join-Path $Root 'assets\app-icon\superimage.ico'
    if (-not (Test-Path $icon)) { throw "Missing $icon" }
    $license = @('LICENSE', 'LICENSE.txt', 'COPYING') | ForEach-Object { Join-Path $Root $_ } | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $license) { throw 'Missing LICENSE (the GPL text) at the repository root' }

    New-Item -ItemType Directory -Force $OutDir | Out-Null
    $out = (Resolve-Path $OutDir).Path
    $work = Join-Path $Root 'target\packaging\windows'
    if (Test-Path $work) { Remove-Item -Recurse -Force $work }
    New-Item -ItemType Directory -Force $work | Out-Null

    # Portable zip: one top-level folder holding both exes and the licence.
    $stem = "superimage-$Version-windows-x64"
    $stage = Join-Path $work $stem
    New-Item -ItemType Directory $stage | Out-Null
    foreach ($exe in $Exes) { Copy-Item (Join-Path $bin $exe) $stage }
    Copy-Item $license (Join-Path $stage 'LICENSE.txt')
    $zip = Join-Path $out "$stem-portable.zip"
    if (Test-Path $zip) { Remove-Item -Force $zip }
    Compress-Archive -Path $stage -DestinationPath $zip -CompressionLevel Optimal
    Write-Host "wrote $zip"

    if ($SkipMsi) { return }

    if (-not (Get-Command wix -ErrorAction SilentlyContinue)) {
        throw 'wix not found: dotnet tool install --global wix --version 7.0.1 (or 5.0.2)'
    }
    $wixVersion = ((& wix --version) -split '\+')[0].Trim()
    if ($LASTEXITCODE -ne 0) { throw "wix --version failed: $wixVersion" }
    Write-Host "WiX $wixVersion, MSI version $msiVersion"

    $rtf = Join-Path $work 'License.rtf'
    Set-Content -Path $rtf -Value (ConvertTo-Rtf (Get-Content -Raw $license)) -Encoding ascii -NoNewline

    # The UI extension must match the WiX version. Without -g it is cached in .wix\extensions
    # under the current folder, so run from the scratch folder and leave the user profile alone.
    Push-Location $work
    try {
        try { Invoke-Native wix extension add "WixToolset.UI.wixext/$wixVersion" }
        catch {
            if ([int]($wixVersion.Split('.')[0]) -ge 7) {
                Write-Warning 'WiX v7+ stops with WIX7015 until its OSMF EULA is accepted: read https://wixtoolset.org/osmf/, then run `wix eula accept wix7`.'
            }
            throw
        }
        $msi = Join-Path $out "$stem.msi"
        Invoke-Native wix build `
            -arch x64 `
            -ext WixToolset.UI.wixext `
            -d "Version=$msiVersion" `
            -d "BinDir=$bin" `
            -d "IconFile=$icon" `
            -d "LicenseRtf=$rtf" `
            -pdbtype none `
            -intermediatefolder (Join-Path $work 'obj') `
            -o $msi `
            (Join-Path $PSScriptRoot 'superimage.wxs')
        # ICE validation needs the Windows Installer service; it runs on GitHub's Windows runners.
        Invoke-Native wix msi validate $msi
    }
    finally { Pop-Location }
    Write-Host "wrote $msi"
}
finally { Pop-Location }
