param(
    [Parameter(Mandatory = $true)]
    [string]$Tag,

    [string]$ChangelogPath = "CHANGELOG.md",
    [string]$ChecksumsPath = "",
    [string]$OutputPath = ""
)

$ErrorActionPreference = "Stop"

$version = $Tag -replace '^v', ''
if (-not (Test-Path $ChangelogPath)) {
    throw "Changelog file not found: $ChangelogPath"
}

$lines = Get-Content -Path $ChangelogPath -Encoding UTF8
$headerPattern = "^##\s+\[" + [regex]::Escape($version) + "\](?:\s+-\s+.*)?$"

$startIdx = -1
for ($i = 0; $i -lt $lines.Count; $i++) {
    if ($lines[$i] -match $headerPattern) {
        $startIdx = $i + 1
        break
    }
}

if ($startIdx -lt 0) {
    throw "Could not find section '## [$version]' in $ChangelogPath"
}

$bodyLines = New-Object System.Collections.Generic.List[string]
for ($i = $startIdx; $i -lt $lines.Count; $i++) {
    if ($lines[$i] -match "^##\s+\[" -or $lines[$i] -match "^\[[^\]]+\]:\s+https?://") {
        break
    }
    $bodyLines.Add($lines[$i])
}

$body = ($bodyLines -join "`n").Trim()
if ([string]::IsNullOrWhiteSpace($body)) {
    throw "Changelog section '## [$version]' in $ChangelogPath is empty"
}

# Find matching compare / tag URL at the bottom of CHANGELOG.md
$compareLine = $lines | Where-Object { $_ -match "^\[$([regex]::Escape($version))\]:\s+(https?://\S+)" } | Select-Object -First 1
$compareUrl = ""
if ($compareLine -and $compareLine -match "^\[[^\]]+\]:\s+(https?://\S+)") {
    $compareUrl = $Matches[1]
}

$sections = New-Object System.Collections.Generic.List[string]
$sections.Add($body)

if ($ChecksumsPath) {
    if (-not (Test-Path $ChecksumsPath)) {
        throw "Checksums file not found: $ChecksumsPath"
    }
    $sums = (Get-Content -Path $ChecksumsPath -Raw).Trim()
    if ($sums) {
        $sections.Add("### Downloads & Verification`n`n- **Installer (recommended):** ``hush-rs-$Tag-windows-x64-setup.exe`` — UAC-free per-user setup (Start Menu + Windows Apps uninstaller).`n- **Portable:** ``hush-rs-$Tag-windows-x64-portable.zip`` — standalone ``hush-rs.exe`` + docs, no installation required.`n`n``````text`n$sums`n``````")
    }
}

if ($compareUrl) {
    $sections.Add("**Full Changelog:** $compareUrl")
}

$finalNotes = ($sections -join "`n`n") + "`n"

if ($OutputPath) {
    $parent = Split-Path -Parent $OutputPath
    if ($parent) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    [System.IO.File]::WriteAllText($OutputPath, $finalNotes, (New-Object System.Text.UTF8Encoding($false)))
    Write-Host "Wrote release notes for $Tag to $OutputPath"
} else {
    Write-Output $finalNotes
}
