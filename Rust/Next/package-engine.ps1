#Requires -Version 7.0
<#
.SYNOPSIS
Prepara el ZIP portátil de CodexKeep a partir de un Release local de confianza.
.DESCRIPTION
Sin -Build no compila ni instala. Ejecuta sólo --check-one y --check sobre una
copia aislada. -Build invoca primero build-engine.ps1 con sus pruebas locales.
La reproducibilidad se refiere al empaquetado de los mismos bytes de Release,
no a dos compilaciones independientes de Rust. No firma ni publica.
#>
[CmdletBinding()]
param(
    [string]$OutputDirectory = (Join-Path $PSScriptRoot '../../.tmp/portable'),
    [string]$ExpectedVersion,
    [ValidatePattern('^[0-9a-fA-F]{64}$')][string]$ExpectedSha256,
    [switch]$Build
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Usa PowerShell 7 x64 en Windows.' }

$destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
$engine = Join-Path $PSScriptRoot 'engine'
if ($Build) {
    Push-Location
    try { & "$PSScriptRoot/build-engine.ps1" | Out-Host }
    finally { Pop-Location }
}

# El manifiesto, el protocolo y el recurso VERSIONINFO deben coincidir.
$manifest = Get-Content -LiteralPath "$engine/Cargo.toml" -Raw
$lock = Get-Content -LiteralPath "$engine/Cargo.lock" -Raw
$reader = Get-Content -LiteralPath "$engine/reader.rs" -Raw
$pattern = '(?m)^name\s*=\s*"native-pilot"\s*\r?\nversion\s*=\s*"(\d+\.\d+\.\d+(?:-[\w.-]+)?)"'
$version = [regex]::Match($manifest, $pattern).Groups[1].Value
if (!$version -or $version -cne [regex]::Match($lock, $pattern).Groups[1].Value -or
    $reader -cnotmatch ('"version"\s*:\s*"' + [regex]::Escape($version) + '"')) {
    throw 'Revisa las versiones del paquete, el bloqueo de Cargo y el cliente de protocolo.'
}
if ($ExpectedVersion -and $version -cne $ExpectedVersion) { throw 'Versión inesperada.' }

$release = Join-Path $engine 'target/release'
$source = Join-Path $release 'CodexKeep.exe'
$pilot = Join-Path $release 'native-pilot.exe'
foreach ($path in $source, $pilot) {
    if (!(Test-Path -LiteralPath $path -PathType Leaf)) { throw 'Falta el Release. Ejecuta ./build-engine.ps1.' }
}
$sha = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash
if ($sha -ne (Get-FileHash -LiteralPath $pilot -Algorithm SHA256).Hash -or
    ($ExpectedSha256 -and $sha -ne $ExpectedSha256)) { throw 'El SHA-256 del Release no coincide.' }
$info = [Diagnostics.FileVersionInfo]::GetVersionInfo($source)
if ($info.ProductName -cne 'CodexKeep' -or $info.OriginalFilename -cne 'CodexKeep.exe' -or
    $info.ProductVersion -cne $version -or $info.FileVersion -cnotin @($version, "$version.0")) {
    throw 'La versión incrustada difiere de Cargo.'
}
$base = "CodexKeep-$version-win-x64-$($sha.Substring(0,12))"
$zip = Join-Path $destination "$base.zip"
$utf8 = [Text.UTF8Encoding]::new($false)

function Get-PortableDigest([byte[]]$Bytes) {
    $algorithm = [Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($algorithm.ComputeHash($Bytes)).Replace('-', '') }
    finally { $algorithm.Dispose() }
}

function Write-PortableOutput([string]$Path, [byte[]]$Bytes) {
    if (Test-Path -LiteralPath $Path) {
        if ((Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne (Get-PortableDigest $Bytes)) {
            throw "Ya existe un archivo distinto. Elige otro directorio de salida. $Path"
        }
        return
    }
    $file = [IO.File]::Open($Path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
    try { $file.Write($Bytes, 0, $Bytes.Length) }
    finally { $file.Dispose() }
}

$bytes = [IO.File]::ReadAllBytes($source)
if ((Get-PortableDigest $bytes) -ne $sha) { throw 'El ejecutable cambió durante la lectura.' }
$memory = [IO.MemoryStream]::new($bytes, $false)
try {
    $pe = [System.Reflection.PortableExecutable.PEReader]::new($memory)
    try {
        $headers = $pe.PEHeaders
        if ($headers.CoffHeader.Machine.ToString() -ne 'Amd64' -or
            $headers.PEHeader.Magic.ToString() -ne 'PE32Plus' -or
            $headers.PEHeader.Subsystem.ToString() -ne 'WindowsGui' -or
            $headers.PEHeader.CorHeaderTableDirectory.Size -ne 0 -or $null -ne $headers.CorHeader) {
            throw 'Se requiere un ejecutable gráfico nativo x64 sin encabezado CLR.'
        }
    } finally { $pe.Dispose() }
} finally { $memory.Dispose() }

# Probar los mismos bytes que se empaquetarán. Cada prueba empieza sin check.log.
$stage = Join-Path ([IO.Path]::GetTempPath()) ("CodexKeep-pack-" + [guid]::NewGuid().ToString('N'))
$probe = Join-Path $stage 'CodexKeep.exe'
$log = Join-Path $stage 'check.log'
$null = New-Item -ItemType Directory -Path $stage
try {
    [IO.File]::WriteAllBytes($probe, $bytes)
    foreach ($mode in '--check-one', '--check') {
        $accounts = if ($mode -eq '--check-one') { 1 } else { 2 }
        $process = Start-Process -FilePath $probe -WorkingDirectory $stage -ArgumentList $mode -WindowStyle Hidden -PassThru
        try {
            if (!$process.WaitForExit(15000)) {
                $process.Kill()
                $null = $process.WaitForExit(5000)
                throw "Tiempo agotado en $mode"
            }
            if ($process.ExitCode -ne 0) { throw "Falló $mode" }
        } finally { $process.Dispose() }
        $report = (Get-Content -LiteralPath $log -Raw).Trim()
        $quota = if ($accounts -eq 1) { 'true' } else { 'false' }
        if ($report -cne "ok panes=6 messages=12 accounts=$accounts quota=$quota clr=false") {
            throw "Resultado inesperado en $mode"
        }
        Remove-Item -LiteralPath $log
    }
    if ((Get-FileHash -LiteralPath $probe -Algorithm SHA256).Hash -ne $sha) {
        throw 'Cambió la copia comprobada.'
    }
} finally {
    foreach ($item in $log, $probe) {
        if (Test-Path -LiteralPath $item -PathType Leaf) { Remove-Item -LiteralPath $item }
    }
    [IO.Directory]::Delete($stage, $false)
}

$guide = @"
CodexKeep $version para Windows x64
Versión de prueba en Rust. Cliente independiente sin afiliación a OpenAI.

Extrae el ZIP en una carpeta de confianza y abre PowerShell allí.
Para explorar seis cuadros simulados sin iniciar Codex ni enviar mensajes, ejecuta

    .\CodexKeep.exe --demo

Para usar conversaciones reales necesitas Codex para Windows con sesión iniciada.
Haz doble clic en CodexKeep.exe. El cliente busca el paquete registrado de Codex
para el usuario actual. Si usas otra instalación de confianza, indica su ruta
completa en PowerShell.
    .\CodexKeep.exe --keep 'RUTA_ABSOLUTA_DE_CODEX.EXE'

Elige la cuenta, el hilo y la carpeta antes de pulsar Enter. En modo real Enter
envía contenido y adjuntos, puede consumir cuota y ejecutar herramientas.
Mayús + Enter añade una línea. Las autorizaciones del modo predeterminado se
gestionan en Codex. El modo directo experimental requiere confirmación para
activarlo y solo admite solicitudes de ejecución individuales compatibles. Si dudas de una entrega, revisa la cola y el historial
antes de repetirla. Crear un chat guarda una conversación real en Codex.

Antes de mover o borrar el ejecutable, desactiva Iniciar con Windows si lo habilitaste.
El programa no requiere instalación. El espacio de trabajo se guarda en
%LOCALAPPDATA%\CodexKeep\Native y se comparte con otros pilotos nativos del
mismo usuario. No abras dos copias a la vez. Eliminar el ZIP o el ejecutable
no borra los datos del perfil ni los hilos de Codex. Conserva privados esos datos.
El paquete no incluye perfiles, credenciales, conversaciones ni el servidor.

La versión indicada corresponde al proyecto Cargo. El SHA-256 identifica los
bytes de esta compilación. Un hash comprueba integridad y no acredita autoría.
Los controles sintéticos verificaron seis cuadros con una y dos cuentas simuladas
sin detectar CLR. No certifican uso prolongado, cuentas reales ni paridad con 1.2.
"@
$guideBytes = $utf8.GetBytes(($guide -replace "\r?\n", [Environment]::NewLine) + [Environment]::NewLine)
$hashes = "$sha  CodexKeep.exe" + [Environment]::NewLine + "$(Get-PortableDigest $guideBytes)  LEEME.txt" + [Environment]::NewLine
$entries = [ordered]@{
    'CodexKeep.exe' = $bytes
    'LEEME.txt' = $guideBytes
    'SHA256SUMS.txt' = $utf8.GetBytes($hashes)
}
$buffer = [IO.MemoryStream]::new()
try {
    $archive = [IO.Compression.ZipArchive]::new($buffer, [IO.Compression.ZipArchiveMode]::Create, $true)
    try {
        foreach ($name in $entries.Keys) {
            $entry = $archive.CreateEntry($name, [IO.Compression.CompressionLevel]::NoCompression)
            $entry.LastWriteTime = [DateTimeOffset]::new(2000, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
            $entry.ExternalAttributes = 0
            $stream = $entry.Open()
            try { $stream.Write($entries[$name], 0, $entries[$name].Length) }
            finally { $stream.Dispose() }
        }
    } finally { $archive.Dispose() }
    $zipBytes = $buffer.ToArray()
} finally { $buffer.Dispose() }

$zipSha = Get-PortableDigest $zipBytes
$null = [IO.Directory]::CreateDirectory($destination)
Write-PortableOutput $zip $zipBytes
Write-PortableOutput "$zip.sha256" ($utf8.GetBytes("$zipSha  $base.zip" + [Environment]::NewLine))
if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $zipSha) { throw 'Error al validar el ZIP.' }
[pscustomobject]@{
    Package = $zip
    Version = $version
    ExeSha256 = $sha
    ZipSha256 = $zipSha
    ClrDetected = $false
}
