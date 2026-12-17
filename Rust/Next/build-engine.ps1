param([switch]$Fetch)
$ErrorActionPreference='Stop'
Set-Location -LiteralPath $PSScriptRoot
. "$PSScriptRoot/msvc.ps1"
$oldPath=$env:Path
$oldHome=$env:CARGO_HOME
$oldLib=$env:LIB
$oldInclude=$env:INCLUDE
try {
    if(Test-Path ../toolchain/bin/cargo.exe){
        $env:Path="$(Resolve-Path ../toolchain/bin);$oldPath"
        $env:CARGO_HOME="$PSScriptRoot/../../.tmp/cargo-home"
    }
    $sdkVersion=Split-Path $sdk -Leaf
    $env:Path="$kits/bin/$sdkVersion/x64;$vc/bin/Hostx64/x64;$env:Path"
    $env:INCLUDE="$kits/Include/$sdkVersion/um;$kits/Include/$sdkVersion/shared;$vc/include;$oldInclude"
    $env:LIB="$vc/lib/x64;$sdk/um/x64;$sdk/ucrt/x64;$oldLib"
    Set-Location engine
    if($Fetch){ cargo fetch --target x86_64-pc-windows-msvc; if($LASTEXITCODE){throw 'Cargo fetch'}; return }
    cargo test --locked
    if($LASTEXITCODE){throw 'Pruebas Rust'}
    cargo build --locked --release
    if($LASTEXITCODE){throw 'Compilación Rust'}
    $imports = & "$vc/bin/Hostx64/x64/dumpbin.exe" /NOLOGO /DEPENDENTS ./target/release/native-pilot.exe
    if ($LASTEXITCODE -or !($imports -match '^\s*KERNEL32\.dll\s*$')) { throw 'No se pudieron verificar las dependencias del ejecutable.' }
    if ($imports -match '^\s*(vcruntime|msvcp|concrt|api-ms-win-crt-|ucrtbase)\S*\.dll\s*$') {
        throw 'El ejecutable requiere el runtime dinámico de C/C++. Revisa la configuración de Cargo y RUSTFLAGS.'
    }
    Copy-Item -LiteralPath ./target/release/native-pilot.exe -Destination ./target/release/CodexKeep.exe
    foreach($mode in @("--check-one","--check")){
        $p=Start-Process -WindowStyle Hidden -FilePath "$PWD/target/release/CodexKeep.exe" -WorkingDirectory $PWD -ArgumentList $mode -PassThru
        if(!$p.WaitForExit(15000) -or $p.ExitCode -ne 0){throw "Verificación nativa $mode"}
        $report=Get-Content check.log -Raw
        if($report -notmatch "ok panes=6 .*clr=false"){throw "Resultado inesperado"}
        Write-Output $report
    }
} finally {
    $env:Path=$oldPath
    $env:CARGO_HOME=$oldHome
    $env:LIB=$oldLib
    $env:INCLUDE=$oldInclude
    Set-Location -LiteralPath $PSScriptRoot
}
