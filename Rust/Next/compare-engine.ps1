#Requires -Version 7.0
# Run the native UI and the WPF reference against the same synthetic messages.
# Build both projects before measuring. The two processes never run together.
$ErrorActionPreference = 'Stop'
$native = Join-Path $PSScriptRoot 'engine/target/release/CodexKeep.exe'
$reference = Join-Path $PSScriptRoot 'reference/bin/Release/net8.0-windows/MatrixVerification.exe'
if (!(Test-Path -LiteralPath $native) -or !(Test-Path -LiteralPath $reference)) {
    throw 'Compila el cliente Rust y el proyecto de referencia antes de medir.'
}
$root = Join-Path $PSScriptRoot "../../.tmp/benchmark-$([DateTime]::Now.Ticks)"
$folder = (New-Item -ItemType Directory -Path $root -Force).FullName
$oldPause = $env:MATRIX_LAB_PAUSE
$env:MATRIX_LAB_PAUSE = '0'
$rows = try {
    foreach ($number in 1..3) {
        $order = if ($number -eq 2) { 'WPF', 'Rust' } else { 'Rust', 'WPF' }
        foreach ($kind in $order) {
            $exe = if ($kind -eq 'Rust') { $native } else { $reference }
            $output = Join-Path $folder "$kind-$number.csv"
            $params = if ($kind -eq 'Rust') { "--bench ""$output""" } else { """$output""" }
            $p = Start-Process -WindowStyle Hidden -FilePath $exe -ArgumentList $params -WorkingDirectory $folder -PassThru
            try {
                if (!$p.WaitForExit(60000) -or $p.ExitCode -ne 0) { throw "Error al medir $kind ($number)" }
            } finally { $p.Dispose() }
            $samples = @(Import-Csv -LiteralPath $output)
            if (($samples.stage -join ',') -ne '4,12,24,idle,scroll') { throw 'Faltan fases de medición' }
            [pscustomobject]@{
                Client = $kind
                Run = $number
                ResidentMiB = [double]$samples[2].ws_mib
                PrivateMiB = [double]$samples[2].private_mib
                PauseCpuMs = [double]$samples[3].cpu_ms - [double]$samples[2].cpu_ms
                ScrollCpuMs = [double]$samples[4].cpu_ms - [double]$samples[3].cpu_ms
                ScrollWallMs = [double]$samples[4].elapsed_ms - [double]$samples[3].elapsed_ms
            }
        }
    }
} finally {
    $env:MATRIX_LAB_PAUSE = $oldPause
}
$rows | Export-Csv -LiteralPath (Join-Path $folder 'runs.csv')
Write-Host "Resultados en $folder"
foreach ($kind in 'Rust', 'WPF') {
    $runs = @($rows | Where-Object Client -eq $kind)
    foreach ($metric in 'ResidentMiB','PrivateMiB','PauseCpuMs','ScrollCpuMs','ScrollWallMs') {
        $sorted = $runs.$metric | Sort-Object
        [pscustomobject]@{ Client = $kind; Metric = $metric; Median = $sorted[1]; Min = $sorted[0]; Max = $sorted[2] }
    }
}
