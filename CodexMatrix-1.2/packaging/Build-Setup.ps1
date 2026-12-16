param(
    [Parameter(Mandatory)][string]$PublishDir,
    [Parameter(Mandatory)][string]$OutputDir
)

$ErrorActionPreference = 'Stop'
$publish = (Resolve-Path -LiteralPath $PublishDir).Path
$output = [System.IO.Directory]::CreateDirectory($OutputDir).FullName
$compiler = Join-Path $env:WINDIR 'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
$icon = Join-Path $PSScriptRoot '../Matrix.ico'
$source = Join-Path $PSScriptRoot 'Setup.cs.in'
$setup = Join-Path $output 'CodexMatrix-Setup.exe'
$resources = @()
$files = @('CodexMatrix.exe', 'CodexMatrix.dll', 'CodexMatrix.deps.json', 'CodexMatrix.runtimeconfig.json')
foreach ($file in $files) {
    $path = Join-Path $publish $file
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing publish file: $file" }
    $resources += "/resource:$path,$file"
}
$extra = Get-ChildItem -LiteralPath $publish | Where-Object { $_.Name -notin $files -and $_.Extension -ne '.pdb' }
if ($extra) { throw "Review additional dependencies before packaging: $($extra.Name -join ', ')" }
$version = [System.Reflection.AssemblyName]::GetAssemblyName((Join-Path $publish 'CodexMatrix.dll')).Version
$metadata = Join-Path ([System.IO.Path]::GetTempPath()) ("matrix-version-" + [guid]::NewGuid().ToString('N') + '.cs')
try {
    Set-Content -LiteralPath $metadata -Value ('[assembly: System.Reflection.AssemblyVersion("' + $version.ToString() + '")]') -Encoding ascii
    & $compiler /nologo /target:winexe /optimize+ /platform:x64 /codepage:65001 "/out:$setup" "/win32icon:$icon" @resources $metadata $source
    if ($LASTEXITCODE -ne 0) { throw 'Could not compile setup' }
}
finally {
    if (Test-Path -LiteralPath $metadata -PathType Leaf) { Remove-Item -LiteralPath $metadata }
}
Get-Item -LiteralPath $setup | Select-Object FullName, Length
