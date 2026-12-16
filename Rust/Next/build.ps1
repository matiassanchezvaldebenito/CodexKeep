$ErrorActionPreference='Stop'
Set-Location -LiteralPath $PSScriptRoot
if (!(Test-Path ../../.tmp/matrix12-publish/CodexMatrix.dll)) {
    throw 'Desde la raíz ejecuta dotnet publish CodexMatrix-1.2/CodexMatrix.csproj -c Release -o .tmp/matrix12-publish'
}
./build-native.ps1
if($LASTEXITCODE){throw 'Rust'}
dotnet build Host/Host.csproj -c Release -m:1
if($LASTEXITCODE){throw 'Host'}
Copy-Item -LiteralPath matrix_native.dll -Destination Host/bin/Release/net8.0-windows/
