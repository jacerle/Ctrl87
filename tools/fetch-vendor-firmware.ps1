<#
.SYNOPSIS
  Downloads the vendor CTRL87 firmware files into work/fw, verifies SHA-256, and writes the
  bare application payload (ABIN header removed) for analysis.
.NOTES
  The files are vendor copyright. They go into the git-ignored work/ folder only.
#>
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = Split-Path -Parent $PSScriptRoot
$out = Join-Path $root 'work\fw'
New-Item -ItemType Directory -Force $out | Out-Null

$base = 'https://focuslab.rdmctmzt.com'
$files = @(
    @{ Url = "$base/fw-files/KeyBoard/36B0_2009_48/0113.bin"; Name = 'c87_keyboard_0113.bin'
       Sha = 'EDC811438AE9C2FCFF67963FF3028F3C02758CD0C6ADACF0A0531ACD25B2B33F'; Payload = 'c87_app_0113_payload_at_0x10002000.bin' },
    @{ Url = "$base/fw-files/KeyBoard/36b0_2002_0/0105.bin"; Name = 'c87_dongle_0105.bin'
       Sha = '9284B62360161696223CDED6F1031F3AD1B8FE2165EB337311B52F80BC70C350'; Payload = 'c87_dongle_0105_payload_at_0x10004000.bin' }
)

foreach ($f in $files) {
    $path = Join-Path $out $f.Name
    if (-not (Test-Path $path)) {
        Invoke-WebRequest -UseBasicParsing $f.Url -OutFile $path
    }
    $hash = (Get-FileHash $path -Algorithm SHA256).Hash
    if ($hash -ne $f.Sha) {
        throw "SHA-256 mismatch for $($f.Name): $hash (expected $($f.Sha)). The vendor may have published a new file."
    }
    $bytes = [IO.File]::ReadAllBytes($path)
    if ([Text.Encoding]::ASCII.GetString($bytes, 0, 4) -ne 'ABIN') {
        throw "$($f.Name) does not start with ABIN"
    }
    [IO.File]::WriteAllBytes((Join-Path $out $f.Payload), $bytes[0x40..($bytes.Length - 1)])
    Write-Output "OK  $($f.Name)  ->  $($f.Payload)"
}
