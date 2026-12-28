param(
    [string]$Stub = "$PSScriptRoot\target\release\aeri-glass-setup.exe",
    [string]$Payload = "$PSScriptRoot\..\..\target\release\ytm-rs.exe",
    [string]$Out = "$PSScriptRoot\..\..\target\release\Aeri-Liquid-Glass-Setup.exe"
)
$ErrorActionPreference = "Stop"
if (-not (Test-Path $Stub)) { throw "Stub not found: $Stub" }
if (-not (Test-Path $Payload)) { throw "Payload not found: $Payload" }

$outDir = Split-Path -Parent $Out
if ($outDir -and -not (Test-Path $outDir)) { New-Item -ItemType Directory -Path $outDir | Out-Null }

$fsOut = [System.IO.File]::Create($Out)
try {
    $fsStub = [System.IO.File]::OpenRead($Stub)
    try { $fsStub.CopyTo($fsOut) } finally { $fsStub.Dispose() }

    $fsPay = [System.IO.File]::OpenRead($Payload)
    try {
        [int64]$payLen = $fsPay.Length
        $fsPay.CopyTo($fsOut)
    } finally { $fsPay.Dispose() }

    $lenBytes = [System.BitConverter]::GetBytes([uint64]$payLen)
    $magic = [System.Text.Encoding]::ASCII.GetBytes("AERIGLAS")
    $fsOut.Write($lenBytes, 0, $lenBytes.Length)
    $fsOut.Write($magic, 0, $magic.Length)
} finally {
    $fsOut.Dispose()
}

$hash = (Get-FileHash $Out -Algorithm SHA256).Hash.ToLower()
$sizeMb = [math]::Round((Get-Item $Out).Length / 1MB, 2)
Write-Host "Packed: $Out ($sizeMb MB)"
Write-Host "SHA-256: $hash"
