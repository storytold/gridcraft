$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') {
    throw 'The verification uses a disposable Windows spooler.'
}
Start-Service Spooler
$out = New-Item -ItemType Directory -Path (Join-Path $PWD 'winprint-pin-output')
$port = Join-Path $out.FullName 'incoming.pdf'
$fixture = Join-Path $out.FullName 'source.pdf'
python .github/qa/build-print-backend-fixture.py $fixture
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$probe = (Resolve-Path -LiteralPath 'shared/target/debug/examples/print_backend_pin.exe').Path
$driver = 'Microsoft Print To PDF'
if (!(Get-PrinterDriver -Name $driver -ErrorAction SilentlyContinue)) { Add-PrinterDriver -Name $driver }
$queue = "Craft winprint QA $([Guid]::NewGuid().ToString('N'))"
Add-PrinterPort -Name $port
try {
    Add-Printer -Name $queue -DriverName $driver -PortName $port
    try {
        $created = Get-Printer -Name $queue
        if ($created.Shared -or $created.PortName -ne $port -or $created.DriverName -ne $driver) { throw 'Expected a private file port.' }
        Set-PrintConfiguration -PrinterName $queue -PaperSize Letter
        $env:CRAFT_PRINT_TRACE = 'stderr'
        & $probe submit $queue $fixture 2>&1 | Tee-Object -FilePath (Join-Path $out.FullName 'submit.log')
        if ($LASTEXITCODE) { throw 'The shared native job failed.' }
        $end = (Get-Date).AddSeconds(45)
        $captured = $false
        do {
            try {
                $bytes = [IO.File]::ReadAllBytes($port)
                $tail = [Math]::Min(100, $bytes.Length)
                if ($tail -and [Text.Encoding]::ASCII.GetString($bytes, $bytes.Length - $tail, $tail).TrimEnd().EndsWith('%%EOF')) {
                    Move-Item -LiteralPath $port -Destination (Join-Path $out.FullName 'submitted.pdf')
                    $captured = $true
                    break
                }
            } catch [IO.IOException] {}
            Start-Sleep -Milliseconds 250
        } while ((Get-Date) -lt $end)
        if (!$captured) { throw 'No complete native output arrived.' }
        & $probe cancel $queue $fixture | Tee-Object -FilePath (Join-Path $out.FullName 'cancel.log')
        if ($LASTEXITCODE) { throw 'The upstream cancellation probe failed.' }
        $end = (Get-Date).AddSeconds(30)
        while (Get-PrintJob -PrinterName $queue) {
            if ((Get-Date) -gt $end) { throw 'A job remained in the private queue after cancellation.' }
            Start-Sleep -Milliseconds 250
        }
        if ((Get-Item -LiteralPath $port -ErrorAction SilentlyContinue).Length -gt 0) { throw 'The cancelled job left file output.' }
    } finally { Remove-Printer -Name $queue }
} finally {
    try {
        $file = Get-PrinterPort | Where-Object Name -eq $port
        if ($file) { Remove-PrinterPort -InputObject $file }
    } catch { Write-Warning "File port cleanup on disposable runner: $_" }
}
