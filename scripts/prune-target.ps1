# Removes the target/ artifacts Cargo never cleans up: build-script variants, incremental
# sessions and example binaries older than -Days. Hot artifacts stay, so the next build is
# still incremental.
#
#   powershell -File scripts/prune-target.ps1 -DryRun   # report only
#   powershell -File scripts/prune-target.ps1           # prune now
#   powershell -File scripts/prune-target.ps1 -IfDue     # prune only when -EveryDays passed
#
# `build-release.cmd` calls it with -IfDue after a successful ship build, so the monthly run
# costs nothing on the builds in between.
param(
    [int]$Days = 7,
    [int]$EveryDays = 30,
    [switch]$IfDue,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$cutoff = (Get-Date).AddDays(-$Days)
$stamp = [System.IO.Path]::Combine($repo, 'target', '.prune-target.stamp')

if ($IfDue -and -not $DryRun -and [System.IO.File]::Exists($stamp)) {
    $since = (Get-Date) - [System.IO.File]::GetLastWriteTime($stamp)
    if ($since.TotalDays -lt $EveryDays) {
        "prune-target: next run in {0:N0} days" -f ($EveryDays - $since.TotalDays)
        return
    }
}

function Get-Bytes([System.IO.FileSystemInfo]$item) {
    if ($item -is [System.IO.DirectoryInfo]) {
        $sum = 0L
        foreach ($file in [System.IO.Directory]::EnumerateFiles($item.FullName, '*', 'AllDirectories')) {
            $sum += (New-Object System.IO.FileInfo $file).Length
        }
        return $sum
    }
    return $item.Length
}

function Remove-ItemBytes([System.IO.FileSystemInfo]$item) {
    if ($DryRun) { return }
    if ($item -is [System.IO.DirectoryInfo]) {
        [System.IO.Directory]::Delete($item.FullName, $true)
    } else {
        [System.IO.File]::Delete($item.FullName)
    }
}

# A directory holding the artifacts of one package variant, as `build/<package>/<hash>`.
function Get-Variants([string]$profilePath) {
    $build = [System.IO.Path]::Combine($profilePath, 'build')
    if (-not [System.IO.Directory]::Exists($build)) { return }
    foreach ($pkg in [System.IO.Directory]::GetDirectories($build)) {
        foreach ($hash in [System.IO.Directory]::GetDirectories($pkg)) {
            New-Object System.IO.DirectoryInfo $hash
        }
    }
}

# Files and directories directly inside a profile folder, such as `debug/examples`.
function Get-Children([string]$path) {
    if (-not [System.IO.Directory]::Exists($path)) { return }
    foreach ($child in (New-Object System.IO.DirectoryInfo $path).GetFileSystemInfos()) {
        $child
    }
}

$total = 0L
foreach ($target in @((Join-Path $repo 'target'), (Join-Path $repo 'examples\demo\target'))) {
    if (-not [System.IO.Directory]::Exists($target)) { continue }
    $name = $target.Substring($repo.Length + 1).Replace('\', '/')
    foreach ($profile in @('debug', 'release')) {
        $profilePath = [System.IO.Path]::Combine($target, $profile)
        $groups = [ordered]@{
            'build variants' = @(Get-Variants $profilePath)
            'incremental'    = @(Get-Children ([System.IO.Path]::Combine($profilePath, 'incremental')))
            'examples'       = @(Get-Children ([System.IO.Path]::Combine($profilePath, 'examples')))
        }
        foreach ($group in $groups.Keys) {
            $freed = 0L
            $count = 0
            foreach ($item in $groups[$group]) {
                if ($item.LastWriteTime -ge $cutoff) { continue }
                $freed += Get-Bytes $item
                $count += 1
                Remove-ItemBytes $item
            }
            if ($count -gt 0) {
                "{0,-12} {1,-16} {2,5} items {3,9:N2} GB" -f $name, "$profile/$group", $count, ($freed / 1GB)
                $total += $freed
            }
        }
    }
}

$verb = if ($DryRun) { 'would free' } else { 'freed' }
"{0} {1:N2} GB (older than {2} days)" -f $verb, ($total / 1GB), $Days
if (-not $DryRun) {
    [System.IO.Directory]::CreateDirectory([System.IO.Path]::GetDirectoryName($stamp)) | Out-Null
    [System.IO.File]::WriteAllText($stamp, (Get-Date).ToString('o'))
}
