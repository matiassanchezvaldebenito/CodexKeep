param([switch]$Fetch)
$ErrorActionPreference='Stop'
Set-Location -LiteralPath $PSScriptRoot
. "$PSScriptRoot/msvc.ps1"
$oldPath=$env:Path
$oldHome=$env:CARGO_HOME
$oldLib=$env:LIB
try {
    if(Test-Path ../toolchain/bin/cargo.exe){
        $env:Path="$(Resolve-Path ../toolchain/bin);$oldPath"
        $env:CARGO_HOME="$PSScriptRoot/../../.tmp/cargo-home"
    }
    $env:Path="$vc/bin/Hostx64/x64;$env:Path"
    $env:LIB="$vc/lib/x64;$sdk/um/x64;$sdk/ucrt/x64;$oldLib"
    Set-Location engine
    if($Fetch){ cargo fetch --target x86_64-pc-windows-msvc; if($LASTEXITCODE){throw 'Cargo fetch'}; return }
    cargo test --locked
    if($LASTEXITCODE){throw 'Pruebas Rust'}
    cargo build --locked --release
    if($LASTEXITCODE){throw 'Compilación Rust'}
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
    Set-Location -LiteralPath $PSScriptRoot
}
