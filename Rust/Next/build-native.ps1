$ErrorActionPreference='Stop'
Set-Location -LiteralPath $PSScriptRoot
$rustc = if (Test-Path ../toolchain/bin/rustc.exe) { '../toolchain/bin/rustc.exe' } else { 'rustc.exe' }
. "$PSScriptRoot/msvc.ps1"
& $rustc native.rs --target x86_64-pc-windows-msvc --edition=2021 --crate-type=cdylib -O -C panic=abort -C codegen-units=1 -C "linker=$vc\bin\Hostx64\x64\link.exe" -L "native=$vc\lib\x64" -L "native=$sdk\um\x64" -L "native=$sdk\ucrt\x64" -o matrix_native.dll
exit $LASTEXITCODE
