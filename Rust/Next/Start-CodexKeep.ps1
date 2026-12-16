param([string]$Import)
$ErrorActionPreference='Stop'
$exe=Join-Path $PSScriptRoot 'engine/target/release/CodexKeep.exe'
if(!(Test-Path -LiteralPath $exe)){throw 'Primero ejecuta ./build-engine.ps1'}
$codex=(Get-Command codex.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
$argsKeep=@('--keep',$codex)
if($Import){$argsKeep+=(Resolve-Path -LiteralPath $Import).Path}
& $exe @argsKeep
