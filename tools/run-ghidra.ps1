<#
.SYNOPSIS
  Wrapper around Ghidra's analyzeHeadless for the CTRL87 project.
.EXAMPLE
  .\tools\run-ghidra.ps1 -Import
  .\tools\run-ghidra.ps1 C87StringRefs.java work\out\refs.txt "ota is running"
#>
param(
    [switch]$Import,
    [Parameter(Position = 0)][string]$Script,
    [Parameter(Position = 1, ValueFromRemainingArguments = $true)][string[]]$ScriptArgs
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$ghidra = Get-ChildItem "$env:LOCALAPPDATA\ghidra-tools" -Directory -Filter 'ghidra_*_PUBLIC' | Select-Object -Last 1
if (-not $ghidra) { throw "Ghidra not found in $env:LOCALAPPDATA\ghidra-tools" }
$headless = Join-Path $ghidra.FullName 'support\analyzeHeadless.bat'
$jdk = Get-ChildItem "$env:LOCALAPPDATA\ghidra-tools" -Directory -Filter 'jdk-25*' | Select-Object -Last 1
if (-not $jdk) { throw "JDK 25 not found in $env:LOCALAPPDATA\ghidra-tools" }
$env:JAVA_HOME = $jdk.FullName
$proj = Join-Path $root 'work\ghidra'
$scripts = Join-Path $root 'tools\ghidra_scripts'
New-Item -ItemType Directory -Force $proj, (Join-Path $root 'work\out') | Out-Null

$argv = @($proj, 'c87')
if ($Import) {
    $argv += @('-import', (Join-Path $root 'work\fw\c87_keyboard_0113.bin'), '-overwrite',
        '-loader', 'BinaryLoader', '-loader-baseAddr', '0x13002000',
        '-processor', 'RISCV:LE:32:thead', '-cspec', 'gcc',
        '-scriptPath', $scripts, '-preScript', 'C87Setup.java', '-postScript', 'C87PostAnalysis.java')
} else {
    $argv += @('-process', '-noanalysis', '-readOnly', '-scriptPath', $scripts)
}
if ($Script) {
    $argv += @('-postScript', $Script) + $ScriptArgs
}
& $headless @argv 2>&1 | Where-Object { "$_" -match 'ERROR|Exception|REPORT: (Analysis|Import|Post)|SCRIPT' } | ForEach-Object { "$_" }
