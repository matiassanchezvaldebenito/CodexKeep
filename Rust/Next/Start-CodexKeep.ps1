param([string]$Import)
$ErrorActionPreference='Stop'
$exe=Join-Path $PSScriptRoot 'engine/target/release/CodexKeep.exe'
if(!(Test-Path -LiteralPath $exe)){throw 'Primero ejecuta ./build-engine.ps1'}
if ($Import) {
    & $exe --import (Resolve-Path -LiteralPath $Import).Path
} else {
    & $exe
}
