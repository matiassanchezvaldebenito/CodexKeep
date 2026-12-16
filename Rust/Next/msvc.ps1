$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs) { throw 'Instala las herramientas C++ x64 de Visual Studio.' }
$version = (Get-Content -LiteralPath "$vs\VC\Auxiliary\Build\Microsoft.VCToolsVersion.default.txt" -Raw).Trim()
$vc = "$vs\VC\Tools\MSVC\$version"
$kits = Get-ItemPropertyValue 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows Kits\Installed Roots' KitsRoot10
$sdk = Get-ChildItem -LiteralPath "$kits\Lib" -Directory |
    Where-Object { (Test-Path -LiteralPath "$_\um\x64\kernel32.lib") -and (Test-Path -LiteralPath "$_\ucrt\x64\ucrt.lib") } |
    Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1 -ExpandProperty FullName
if (!$sdk) { throw 'Instala el SDK de Windows con las bibliotecas x64.' }
