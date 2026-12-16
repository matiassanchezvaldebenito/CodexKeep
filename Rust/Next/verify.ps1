Set-Location -LiteralPath $PSScriptRoot
$log="$PWD\verify-$([DateTime]::Now.Ticks).log"
$p=Start-Process -WindowStyle Hidden -FilePath "$PWD\Host\bin\Release\net8.0-windows\MatrixVerification.exe" -ArgumentList "--verify `"$log`"" -PassThru
if(!$p.WaitForExit(25000)){throw "Timeout"}
Get-Content $log
if ($p.ExitCode -or (Get-Content $log -Tail 1) -ne 'FIN'){throw "Failed $($p.ExitCode)"}
