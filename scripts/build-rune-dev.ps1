#requires -Version 7.0
<#
.SYNOPSIS
Build the Windows development executable with Cargo's development cache.
.DESCRIPTION
Run from any directory. Only the final Rune binary selects the optional linker.
#>
[CmdletBinding()]
param(
    [ValidateSet('msvc', 'lld')]
    [string] $Linker = 'lld',
    [switch] $NoCache
)

$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'This script targets Windows MSVC.' }
$previousIncremental = $env:CARGO_INCREMENTAL
Push-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
try {
    if ($NoCache) { $env:CARGO_INCREMENTAL = '0' }
    $target = (& cargo +1.100.0 metadata --locked --offline --format-version 1 --no-deps |
        ConvertFrom-Json).target_directory
    if ($LASTEXITCODE -ne 0 -or -not $target) { throw 'Cannot locate Cargo target directory.' }
    $flags = @()
    $cache = Join-Path $target 'debug/incremental'
    if ($Linker -eq 'lld') { $flags += '-C', 'linker=rust-lld' }

    $timer = [Diagnostics.Stopwatch]::StartNew()
    & cargo +1.100.0 rustc --locked --offline -j 1 --bin neuromita --timings -- @flags
    if ($LASTEXITCODE -ne 0) { throw "Cargo failed with exit code $LASTEXITCODE" }
    $timer.Stop()
    $bytes = 0
    if ($env:CARGO_INCREMENTAL -ne '0' -and (Test-Path -LiteralPath $cache)) {
        $bytes = (Get-ChildItem -LiteralPath $cache -File -Recurse |
            Measure-Object -Property Length -Sum).Sum
    }
    [pscustomobject]@{
        Target = $target
        Linker = $Linker
        Seconds = [Math]::Round($timer.Elapsed.TotalSeconds, 2)
        DebugCacheMiB = [Math]::Round($bytes / 1MB, 1)
    }
}
finally {
    if ($NoCache) {
        if ($null -eq $previousIncremental) {
            Remove-Item -LiteralPath Env:CARGO_INCREMENTAL -ErrorAction SilentlyContinue
        } else {
            $env:CARGO_INCREMENTAL = $previousIncremental
        }
    }
    Pop-Location
}
