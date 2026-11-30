# Writes the GitHub release body to notes.md.
# Usage: release-notes.ps1 -Tag v0.1.0-build.3 -Repo owner/name -RunNumber 3 -RunId 123 -Sha abc -ExeSizeMb 1.0
param(
    [Parameter(Mandatory)] [string] $Tag,
    [Parameter(Mandatory)] [string] $Repo,
    [Parameter(Mandatory)] [string] $RunNumber,
    [Parameter(Mandatory)] [string] $RunId,
    [Parameter(Mandatory)] [string] $Sha,
    [Parameter(Mandatory)] [string] $ExeSizeMb,
    [string] $Out = "notes.md"
)
$ErrorActionPreference = "Stop"

# Changes since the previous release tag (all history for the first release).
# Newest reachable v* tag, without `git describe` (it writes to stderr when there are none).
$prev = @(git tag --merged HEAD --list "v*" --sort=-creatordate) | Select-Object -First 1
if (-not $prev) { $prev = $null }
$range = if ($prev) { "$prev..HEAD" } else { "HEAD" }
$log = @(git log $range --no-merges --pretty=format:"- %s ([%h](https://github.com/$Repo/commit/%H))")
if ($log.Count -eq 0) { $log = @("- No code changes since $prev") }
$global:LASTEXITCODE = 0

$sums = (Get-Content dist/SHA256SUMS.txt) -join "`n"
$fence = '```'
$lines = @(
    "## diskwipe $Tag"
    ""
    "Inspect, overwrite and firmware-sanitize physical disks on Windows, from a simple native window or the command line."
    ""
    "### Download"
    ""
    "| File | What it is |"
    "|---|---|"
    "| **diskwipe.exe** | The program ($ExeSizeMb MB, nothing to install). Double-click it for the window, or run ``diskwipe --help`` in a terminal. |"
    "| diskwipe-$Tag-windows-x64.zip | The exe plus README, LICENSE and CHANGELOG |"
    "| SHA256SUMS.txt | SHA-256 checksums of the files above |"
    ""
    "> [!WARNING]"
    "> Wiping destroys **all data** on the selected disk. diskwipe refuses the Windows disk, pagefile disks and boot disks,"
    "> and asks you to type the disk's serial number, but it cannot stop you choosing the wrong data disk."
    "> Read [Safety](https://github.com/$Repo#safety) before you use it."
    ""
    "### Quick start"
    ""
    $fence
    "diskwipe                 # open the window"
    "diskwipe list            # list disks"
    "diskwipe info 1          # details, and whether a wipe is allowed"
    "diskwipe wipe 1          # dry run: shows the plan, writes nothing"
    "diskwipe wipe 1 --execute --confirm-serial <SERIAL>   # really wipe (as administrator)"
    $fence
    ""
    "### Changes"
    ""
) + $log + @(
    ""
)
if ($prev) { $lines += @("**Full diff:** https://github.com/$Repo/compare/$prev...$Tag", "") }
$lines += @(
    "### Checksums (SHA-256)"
    ""
    $fence
    $sums
    $fence
    ""
    "Built by [GitHub Actions run #$RunNumber](https://github.com/$Repo/actions/runs/$RunId) from commit $Sha."
)
$lines -join "`n" | Set-Content -Encoding utf8 $Out
Get-Content $Out
