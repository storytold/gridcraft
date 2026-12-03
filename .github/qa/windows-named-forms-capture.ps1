param([Parameter(Mandatory)][string]$Binary)

. "$PSScriptRoot/windows-forms-inventory.ps1" -DefineOnly
$Binary = (Resolve-Path -LiteralPath $Binary).Path
$driver = 'MS Publisher Imagesetter'
$package = Get-WindowsDriver -Online -All |
    Where-Object { $_.Inbox -and [IO.Path]::GetFileName($_.OriginalFileName) -eq 'prnge001.inf' } |
    Select-Object -First 1
if (!$package) { throw 'Required inbox PostScript v3 driver is missing.' }
$signed = Get-ChildItem -LiteralPath (Split-Path -Parent $package.OriginalFileName) -Filter '*.cat' |
    ForEach-Object { Get-AuthenticodeSignature -LiteralPath $_.FullName } |
    Where-Object { $_.Status -eq 'Valid' -and $_.SignerCertificate.Subject -like 'CN=Microsoft Windows,*' }
if (!$signed) { throw 'Expected a Microsoft-signed inbox PostScript driver.' }
if (!(Get-PrinterDriver -Name $driver -ErrorAction SilentlyContinue)) {
    Add-PrinterDriver -Name $driver -InfPath $package.OriginalFileName
}
$tag = [Guid]::NewGuid().ToString('N')
$nameSuffix = $tag.Substring(0, 8)
$name = "GridCraft QA $tag custom"
$out = New-Item -ItemType Directory -Path (Join-Path $PWD 'gridcraft-windows-named-forms-output')
$port = Join-Path $out.FullName 'incoming.prn'
$forms = @()
$server = [System.Printing.LocalPrintServer]::new()
try {
    Add-PrinterPort -Name $port
    Add-Printer -Name $name -DriverName $driver -PortName $port
    $queue = Get-Printer -Name $name
    if ($queue.PortName -ne $port -or $queue.Shared -or $queue.DriverName -ne $driver) {
        throw 'Expected a private file-only queue.'
    }
    Set-PrintConfiguration -PrinterName $name -PaperSize Letter
    foreach ($label in "Craft Left $nameSuffix", "Craft Right $nameSuffix") {
        [CraftTestForms]::Register($name, $label, 195000, 265000)
        $forms += $label
    }
    Save-Capabilities $server $name (Join-Path $out.FullName 'capabilities.xml')
    [pscustomobject]@{ Driver = $driver; Names = $forms; Width = 195000; Height = 265000 } |
        ConvertTo-Json | Out-File -Encoding utf8 -FilePath (Join-Path $out.FullName 'registration.json')
    $env:GRIDCRAFT_WINDOWS_PRINT_TEST = $tag
    $env:GRIDCRAFT_WINDOWS_NAMED_FORM_CAPTURE = $port
    & $Binary --exact print::windows_paper_qa::file_print_switches_windows_stock_and_only_prints_the_visible_worksheet_selection --nocapture |
        Tee-Object -Variable lines
    $result = $LASTEXITCODE
    $lines | Set-Content -Encoding UTF8 -LiteralPath (Join-Path $out.FullName 'gridcraft.log')
    if ($result) { throw "GridCraft named-form test failed with status $result." }
    if (Get-PrintJob -PrinterName $name) { throw 'Expected a drained private queue.' }
} finally {
    foreach ($form in $forms) {
        try { [CraftTestForms]::Unregister($name, $form) } catch { Write-Warning "Form cleanup: $_" }
    }
    if (Get-Printer -Name $name -ErrorAction SilentlyContinue) { Remove-Printer -Name $name }
    try {
        $filePort = Get-PrinterPort | Where-Object Name -eq $port
        if ($filePort) { Remove-PrinterPort -InputObject $filePort }
    } catch { Write-Warning "File port cleanup on disposable runner: $_" }
    $server.Dispose()
}
