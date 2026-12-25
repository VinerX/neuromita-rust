#requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Candidate,
    [ValidateRange(10, 120)][int]$Seconds = 20
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Confirm-QaOwner([int]$Port) {
    $listener = @(Get-NetTCPConnection -LocalAddress 127.0.0.1 -LocalPort $Port -State Listen)
    if ($listener.Count -ne 1) { throw 'Ambiguous listener' }
    $ownerId = $listener[0].OwningProcess
    $owner = Get-CimInstance Win32_Process -Filter "ProcessId = $ownerId"
    if ($owner.ExecutablePath -ne $exe -or
        $owner.CommandLine.Trim() -notin @($launch, "$exe $arguments")) {
        throw 'Candidate or profile mismatch'
    }
    return $ownerId
}

function Read-QaFrame([System.Diagnostics.Stopwatch]$Clock) {
    $remaining = 5000 - $Clock.ElapsedMilliseconds
    if ($remaining -le 0) { throw 'IPC timeout' }
    $line = $reader.ReadLineAsync().WaitAsync([timespan]::FromMilliseconds($remaining)).GetAwaiter().GetResult()
    if (!$line -or $line.Length -gt 8MB) { throw 'Invalid IPC frame' }
    $frame = ConvertFrom-Json -InputObject $line -AsHashtable -NoEnumerate
    if ($frame -isnot [System.Collections.IDictionary]) { throw 'Expected JSON object' }
    return $frame
}

function Invoke-QaCommand([hashtable]$Request) {
    $id = [guid]::NewGuid().ToString()
    $Request['command_id'] = $id
    $writer.WriteLine((ConvertTo-Json -InputObject $Request -Depth 5 -Compress))
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    do {
        $frame = Read-QaFrame $clock
        # The server also pushes full settings, including immediately after connected.
        if ($frame['type'] -ceq 'settings' -and !$frame.Contains('command_id')) { continue }
        if ($frame['command_id'] -cne $id -or $frame['type'] -cne $Request.command) {
            throw 'Unexpected IPC reply'
        }
        $key = if ($Request.command -ceq 'presenter_admin_read') { 'snapshot' } else { 'result' }
        $body = $frame[$key]
        if ($body['source'] -cne 'settings_presenter' -or
            ($body['revision'] -isnot [long] -and $body['revision'] -isnot [int]) -or $body['revision'] -lt 0) {
            throw 'Invalid presenter response'
        }
        return $frame
    } while ($true)
}

function Read-QaSettings([string]$Area) {
    $reply = Invoke-QaCommand @{
        command = 'presenter_admin_read'
        query = @{ query = 'settings'; area = $Area }
    }
    $snapshot = $reply['snapshot']
    if ($snapshot['area'] -cne $Area -or $snapshot['closed'] -isnot [bool] -or
        $snapshot['closed'] -or $snapshot['evidence_level'] -cne 'presenter_snapshot') {
        throw 'Invalid settings snapshot'
    }
    return $reply
}

function Confirm-QaState([bool]$Hidden, [long]$Revision = -1, [string]$ExpectedRest) {
    $interface = Read-QaSettings interface
    $read = $interface['snapshot']
    $values = $read['values']
    if ($values['hide_private'] -isnot [bool] -or $values['hide_private'] -ne $Hidden -or
        ($Revision -ge 0 -and $read['revision'] -ne $Revision)) {
        throw 'Wrong privacy readback'
    }
    $tts = (Read-QaSettings tts)['snapshot']
    $voice = $tts['values']
    $auto = $voice['preferences']['telegram_auto_connect']
    if ($tts['revision'] -ne $read['revision'] -or $voice['backend'] -cne 'telegram' -or
        $voice['enabled'] -isnot [bool] -or $voice['enabled'] -or
        $auto -isnot [bool] -or $auto) {
        throw 'Unexpected Voice state'
    }
    $readback = $values['hide_private']
    [void]$values.Remove('hide_private')
    $rest = ConvertTo-Json -InputObject @($values, $voice) -Depth 64 -Compress
    if ($Revision -ge 0 -and $rest -cne $ExpectedRest) { throw 'Other settings changed' }
    Write-Host "READ id=$($interface['command_id']) revision=$($read['revision']) hide_private=$readback telegram=True tts=False auto=False"
    return @{ Revision = $read['revision']; Rest = $rest }
}

function Wait-QaWindow([string]$Instruction) {
    Write-Host "$Instruction ($Seconds s)"
    Start-Sleep -Seconds $Seconds
}

$client = $null
$stage = 'offline setup'
try {
    if (!$IsWindows -or $Candidate -notmatch '^[a-zA-Z]:\\.*\.exe$') { throw 'Local Windows EXE required' }
    $exe = (Get-Item -LiteralPath $Candidate).FullName
    $hash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
    $root = [System.IO.Directory]::CreateTempSubdirectory('telegram-qa-').FullName
    $data = Join-Path $root 'profile'
    $game = Join-Path $root 'empty-game'
    $arguments = "--data-dir ""$data"" --unity-dir ""$game"""
    $launch = """$exe"" $arguments"
    if ($launch -match '[%!\r\n]') { throw 'Unsafe cmd path' }
    Write-Host "SHA256=$hash"
    Write-Host "Isolated offline environment only. Run manually in cmd.exe, from $root"
    Write-Host "cd /d ""$root"""
    Write-Host $launch
    $stage = 'LocalControl listener and candidate command line'
    $port = [uint16](Read-Host 'LocalControl port from General (before opening Voice)')
    if (!$port -or $port -eq 12345) { throw 'Unexpected port' }
    $ownerId = Confirm-QaOwner $port
    if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -cne $hash) { throw 'EXE changed' }
    Write-Host "PID=$ownerId LocalControl=127.0.0.1:$port"
    $stage = 'operator readiness'
    if ((Read-Host 'Open Voice / Telegram, enter README fixtures, then type READY here') -cne 'READY') {
        throw 'Cancelled'
    }

    $stage = 'verified LocalControl connection'
    if ((Confirm-QaOwner $port) -ne $ownerId) { throw 'Owner changed' }
    $client = [System.Net.Sockets.TcpClient]::new()
    [void]$client.ConnectAsync([ipaddress]::Loopback, $port).WaitAsync([timespan]::FromSeconds(5)).GetAwaiter().GetResult()
    $endpoint = @{
        LocalAddress = '127.0.0.1'
        LocalPort = $port
        RemoteAddress = '127.0.0.1'
        RemotePort = $client.Client.LocalEndPoint.Port
    }
    $peer = @(Get-NetTCPConnection @endpoint -State Established)
    if ($peer.Count -ne 1 -or $peer[0].OwningProcess -ne $ownerId -or
        (Confirm-QaOwner $port) -ne $ownerId) { throw 'Wrong peer' }
    $client.SendTimeout = 5000
    $utf8 = [System.Text.UTF8Encoding]::new($false, $true)
    $reader = [System.IO.StreamReader]::new($client.GetStream(), $utf8)
    $writer = [System.IO.StreamWriter]::new($client.GetStream(), $utf8)
    $writer.NewLine = [char]10
    $writer.AutoFlush = $true
    $stage = 'LocalControl handshake'
    $hello = Read-QaFrame ([System.Diagnostics.Stopwatch]::StartNew())
    if ($hello['type'] -cne 'connected' -or $hello['client_id'] -isnot [string] -or
        !$hello['client_id']) { throw 'Invalid handshake' }

    $stage = 'masked baseline'
    $baseline = Confirm-QaState $true
    $revision = $baseline.Revision
    $hidden = $true
    Wait-QaWindow 'Focus API Hash at end. Type 0. Keep Voice and focus throughout'
    foreach ($suffix in '1','2','3','4') {
        $stage = "step $suffix precondition"
        $null = Confirm-QaState $hidden $revision $baseline.Rest
        $hidden = !$hidden
        $stage = "step $suffix write"
        $write = @{
            command = 'presenter_admin_write'
            change = @{ change = 'settings'; field = 'hide_private'; value = $hidden }
        }
        $ack = (Invoke-QaCommand $write)['result']
        if ($ack['field'] -cne 'hide_private' -or $ack['revision'] -ne ($revision + 1)) {
            throw 'Unexpected write revision'
        }
        $revision = $ack['revision']
        Write-Host "WRITE id=$($write.command_id) revision=$revision hide_private=$hidden"
        $stage = "step $suffix readback"
        $null = Confirm-QaState $hidden $revision $baseline.Rest
        Wait-QaWindow "STEP $suffix confirmed. Check fields and append $suffix in API Hash"
    }
    $stage = 'final masked readback'
    $null = Confirm-QaState $true $revision $baseline.Rest
    Write-Host 'IPC PASS | UI UNVERIFIED. Check final draft manually per README, then close the candidate.'
} catch {
    Write-Host "IPC INCOMPLETE/FAIL at $stage (line $($_.InvocationInfo.ScriptLineNumber)). No retries. Close the QA candidate and discard the temporary profile."
    exit 1
} finally {
    if ($null -ne $client) { $client.Dispose() }
}
