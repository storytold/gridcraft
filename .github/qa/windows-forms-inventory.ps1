param([switch]$DefineOnly)

$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') {
    throw 'The test adds private queues and temporary forms on a disposable hosted Windows machine.'
}
Start-Service Spooler
Add-Type -AssemblyName System.Printing, ReachFramework
Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class CraftTestForms {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct FormInfo {
        public uint Flags;
        public string Name;
        public int Width, Height;
        public int Left, Top, Right, Bottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PrinterDefaults {
        public IntPtr DataType, DevMode;
        public uint DesiredAccess;
    }

    [DllImport("winspool.drv", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool OpenPrinter(string name, out IntPtr printer, ref PrinterDefaults defaults);
    [DllImport("winspool.drv", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool AddForm(IntPtr printer, uint level, ref FormInfo form);
    [DllImport("winspool.drv", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool DeleteForm(IntPtr printer, string name);
    [DllImport("winspool.drv")]
    private static extern bool ClosePrinter(IntPtr printer);

    public static void Register(string queue, string name, int width, int height) {
        var defaults = new PrinterDefaults { DesiredAccess = 4 };
        IntPtr printer;
        if (!OpenPrinter(queue, out printer, ref defaults)) {
            throw new Win32Exception(Marshal.GetLastWin32Error());
        }
        try {
            var form = new FormInfo { Name = name, Width = width, Height = height, Right = width, Bottom = height };
            if (!AddForm(printer, 1, ref form)) { throw new Win32Exception(Marshal.GetLastWin32Error()); }
        } finally { ClosePrinter(printer); }
    }

    public static void Unregister(string queue, string name) {
        var defaults = new PrinterDefaults { DesiredAccess = 4 };
        IntPtr printer;
        if (!OpenPrinter(queue, out printer, ref defaults)) {
            throw new Win32Exception(Marshal.GetLastWin32Error());
        }
        try {
            if (!DeleteForm(printer, name)) { throw new Win32Exception(Marshal.GetLastWin32Error()); }
        } finally { ClosePrinter(printer); }
    }
}
'@

function Save-Capabilities($Server, $QueueName, $Path) {
    $queue = $Server.GetPrintQueue($QueueName)
    try {
        $queue.Refresh()
        $source = $queue.GetPrintCapabilitiesAsXml()
        try {
            $destination = [IO.File]::Create($Path)
            try { $source.CopyTo($destination) } finally { $destination.Dispose() }
        } finally { $source.Dispose() }
    } finally { $queue.Dispose() }
}

if ($DefineOnly) { return }

$out = New-Item -ItemType Directory -Path (Join-Path $PWD 'windows-form-inventory')
$tag = [Guid]::NewGuid().ToString('N').Substring(0, 8)
$names = "Craft Left $tag", "Craft Right $tag"
$server = [System.Printing.LocalPrintServer]::new()
$models = @(
    @{ Model='Microsoft Print To PDF'; Package=$null; Key='pdf' },
    @{ Model='Microsoft PS Class Driver'; Package='prnms005.inf'; Key='psv4' },
    @{ Model='MS Publisher Imagesetter'; Package='prnge001.inf'; Key='psv3' }
)
try {
    foreach ($entry in $models) {
        $folder = New-Item -ItemType Directory -Path (Join-Path $out.FullName $entry.Key)
        $driver = $entry.Model
        $queue = "Craft form QA $tag $($entry.Key)"
        $port = Join-Path $folder.FullName 'private-output.prn'
        $forms = @()
        try {
            if (!(Get-PrinterDriver -Name $driver -ErrorAction SilentlyContinue)) {
                if ($entry.Package) {
                    $package = Get-WindowsDriver -Online -All |
                        Where-Object { $_.Inbox -and [IO.Path]::GetFileName($_.OriginalFileName) -eq $entry.Package } |
                        Select-Object -First 1
                    if (!$package) { throw "Required inbox driver was not found: $($entry.Package)" }
                    Add-PrinterDriver -Name $driver -InfPath $package.OriginalFileName
                } else {
                    Add-PrinterDriver -Name $driver
                }
            }
            Add-PrinterPort -Name $port
            Add-Printer -Name $queue -DriverName $driver -PortName $port
            $created = Get-Printer -Name $queue
            if ($created.PortName -ne $port -or $created.Shared -or $created.DriverName -ne $driver) {
                throw 'Expected a private file-only queue.'
            }
            Save-Capabilities $server $queue (Join-Path $folder.FullName 'before.xml')
            foreach ($name in $names) {
                [CraftTestForms]::Register($queue, $name, 195000, 265000)
                $forms += $name
            }
            [pscustomobject]@{ Driver = $driver; Names = $forms; Width = 195000; Height = 265000 } |
                ConvertTo-Json | Out-File -Encoding utf8 -FilePath (Join-Path $folder.FullName 'registration.json')
            Save-Capabilities $server $queue (Join-Path $folder.FullName 'after.xml')
        } catch {
            $_ | Out-String | Out-File -Encoding utf8 -FilePath (Join-Path $folder.FullName 'failure.txt')
            Write-Warning "$($entry.Key): $_"
        } finally {
            foreach ($name in $forms) {
                try { [CraftTestForms]::Unregister($queue, $name) } catch { Write-Warning "Form cleanup: $_" }
            }
            if (Get-Printer -Name $queue -ErrorAction SilentlyContinue) { Remove-Printer -Name $queue }
            # The disposable runner tears down local file ports when released.
        }
    }
} finally { $server.Dispose() }
