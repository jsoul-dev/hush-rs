param(
    [Parameter(Mandatory = $true)]
    [ValidateSet("doctor", "launch", "drive-cli", "drive-config", "drive-tray", "cleanup")]
    [string]$Action,

    [string]$Binary = "target\release\mic-toggle.exe",
    [string]$EvidenceDir = (Join-Path $env:TEMP "mic-toggle-verify\proof")
)

$ErrorActionPreference = "Stop"

$ScratchDir = Join-Path $env:TEMP "mic-toggle-verify"
$PidFile = Join-Path $ScratchDir "instance.pid"
$TestConfigFile = Join-Path $ScratchDir "test-config.ini"
$BomConfigFile = Join-Path $ScratchDir "bom-config.ini"
New-Item -ItemType Directory -Force -Path $ScratchDir | Out-Null
New-Item -ItemType Directory -Force -Path $EvidenceDir | Out-Null

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class MicVerifyWin32 {
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern IntPtr FindWindow(string cls, string title);
    [DllImport("user32.dll")]
    public static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")]
    public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
}
"@

function Get-ExePath {
    if (-not (Test-Path $Binary)) {
        throw "Binary not found at '$Binary'. Run 'cargo build --release' first."
    }
    return (Resolve-Path $Binary).Path
}

function Invoke-MicCli([string]$Exe, [string[]]$CliArgs) {
    $prevPref = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $out = & $Exe @CliArgs 2>&1 | Out-String
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevPref
    }
    return [PSCustomObject]@{
        Command  = "$Exe $($CliArgs -join ' ')"
        Output   = $out.Trim()
        ExitCode = $code
    }
}

function Restore-MicState([string]$Exe, [string]$InitialStatusLine) {
    if ($InitialStatusLine -like "Mic: MUTED*") {
        $null = Invoke-MicCli $Exe @("--all-mics", "--mute")
    } elseif ($InitialStatusLine -like "Mic: ON*") {
        $null = Invoke-MicCli $Exe @("--all-mics", "--unmute")
    }
}

function Get-OwnedPid {
    if (-not (Test-Path $PidFile)) { return $null }
    $raw = (Get-Content $PidFile -ErrorAction SilentlyContinue | Select-Object -First 1)
    if ($raw -match '^\d+$') { return [int]$raw }
    return $null
}

function Ensure-NoForeignInstance {
    $owned = Get-OwnedPid
    $running = Get-Process -Name "mic-toggle" -ErrorAction SilentlyContinue
    foreach ($p in $running) {
        if ($null -eq $owned -or $p.Id -ne $owned) {
            throw "Refusing to drive tray: a non-verification mic-toggle process (PID $($p.Id)) is already running. Stop it manually or run only read-only checks."
        }
    }
}

switch ($Action) {
    "doctor" {
        $exe = Get-ExePath
        $item = Get-Item $exe
        $status = Invoke-MicCli $exe @("--all-mics", "--status")
        $owned = Get-OwnedPid
        $running = @(Get-Process -Name "mic-toggle" -ErrorAction SilentlyContinue)
        Write-Host "BINARY: $($item.FullName) ($($item.Length) bytes, updated $($item.LastWriteTime))"
        Write-Host "MIC_STATUS: $($status.Output) (exit=$($status.ExitCode))"
        if ($running.Count -eq 0) {
            Write-Host "INSTANCE: none running (ready for isolated tray launch)"
        } else {
            foreach ($p in $running) {
                $ownerTag = if ($owned -eq $p.Id) { "verification-owned" } else { "external-user-owned" }
                Write-Host "INSTANCE: PID=$($p.Id) ($ownerTag)"
            }
        }
        if ($status.ExitCode -ne 0) { exit 1 }
    }

    "launch" {
        $exe = Get-ExePath
        Ensure-NoForeignInstance
        $existingOwned = Get-OwnedPid
        if ($null -ne $existingOwned -and (Get-Process -Id $existingOwned -ErrorAction SilentlyContinue)) {
            Write-Host "ALREADY_LAUNCHED: PID=$existingOwned"
            exit 0
        }

        Remove-Item -Force $TestConfigFile -ErrorAction SilentlyContinue
        $proc = Start-Process -FilePath $exe -ArgumentList @("--no-sound", "--config", $TestConfigFile) -PassThru
        Set-Content -Path $PidFile -Value $proc.Id

        $hwnd = [IntPtr]::Zero
        for ($i = 0; $i -lt 20; $i++) {
            Start-Sleep -Milliseconds 100
            $hwnd = [MicVerifyWin32]::FindWindow("MicToggleShiftZWindowClass", "Mic Toggle")
            if ($hwnd -ne [IntPtr]::Zero) { break }
        }
        if ($hwnd -eq [IntPtr]::Zero) {
            throw "mic-toggle window did not appear after launch (PID=$($proc.Id))."
        }
        [uint32]$winPid = 0
        [void][MicVerifyWin32]::GetWindowThreadProcessId($hwnd, [ref]$winPid)
        if ($winPid -ne $proc.Id) {
            throw "Window HWND=$hwnd belongs to PID=$winPid, expected owned PID=$($proc.Id)."
        }
        Write-Host "LAUNCHED: PID=$($proc.Id) HWND=$hwnd"
    }

    "drive-cli" {
        $exe = Get-ExePath
        Remove-Item -Force $TestConfigFile -ErrorAction SilentlyContinue
        $log = New-Object System.Collections.Generic.List[string]
        $log.Add("FEATURE: cli-control")
        $log.Add("TIMESTAMP: $(Get-Date -Format o)")

        $initial = Invoke-MicCli $exe @("--config", $TestConfigFile, "--status")
        $log.Add("INITIAL: [$($initial.ExitCode)] $($initial.Output)")
        if ($initial.ExitCode -ne 0) {
            $log | Set-Content (Join-Path $EvidenceDir "cli-proof.txt")
            throw "Cannot drive CLI: no active microphone ($($initial.Output))."
        }

        try {
            $muted = Invoke-MicCli $exe @("--config", $TestConfigFile, "--mute")
            $log.Add("MUTE: [$($muted.ExitCode)] $($muted.Output)")
            if ($muted.ExitCode -ne 0 -or $muted.Output -notlike "Mic: MUTED*") {
                throw "Expected Mic: MUTED, got '$($muted.Output)'"
            }

            $unmuted = Invoke-MicCli $exe @("--config", $TestConfigFile, "--unmute")
            $log.Add("UNMUTE: [$($unmuted.ExitCode)] $($unmuted.Output)")
            if ($unmuted.ExitCode -ne 0 -or $unmuted.Output -notlike "Mic: ON*") {
                throw "Expected Mic: ON, got '$($unmuted.Output)'"
            }

            $toggled = Invoke-MicCli $exe @("--config", $TestConfigFile, "--toggle")
            $log.Add("TOGGLE: [$($toggled.ExitCode)] $($toggled.Output)")
            if ($toggled.ExitCode -ne 0 -or $toggled.Output -notlike "Mic: MUTED*") {
                throw "Expected Mic: MUTED after toggle from ON, got '$($toggled.Output)'"
            }

            $defStatus = Invoke-MicCli $exe @("--config", $TestConfigFile, "--default-mic", "--status")
            $log.Add("DEFAULT_MIC_STATUS: [$($defStatus.ExitCode)] $($defStatus.Output)")
            if ($defStatus.ExitCode -ne 0) { throw "Expected --default-mic --status to succeed" }

            $allStatus = Invoke-MicCli $exe @("--config", $TestConfigFile, "--all-mics", "--status")
            $log.Add("ALL_MICS_STATUS: [$($allStatus.ExitCode)] $($allStatus.Output)")
            if ($allStatus.ExitCode -ne 0) { throw "Expected --all-mics --status to succeed" }

            $help = Invoke-MicCli $exe @("--help")
            $hasNewFlags = ($help.Output -match "--default-mic") -and ($help.Output -match "--sound") -and ($help.Output -match "--config")
            $log.Add("HELP: [$($help.ExitCode)] hasNewFlags=$hasNewFlags")
            if ($help.ExitCode -ne 0 -or -not $hasNewFlags) {
                throw "Expected --help to exit 0 and document --default-mic, --sound, --config"
            }

            $conflicts = @(
                @{ Name = "CONFLICT_MODES"; Args = @("--status", "--toggle") },
                @{ Name = "CONFLICT_SCOPE"; Args = @("--all-mics", "--default-mic", "--status") },
                @{ Name = "CONFLICT_SOUND"; Args = @("--sound", "--no-sound") },
                @{ Name = "CONFLICT_TRAY_NOSOUND"; Args = @("--status", "--no-sound") },
                @{ Name = "CONFLICT_TRAY_HOTKEY"; Args = @("--toggle", "--hotkey", "shift+z") }
            )
            foreach ($c in $conflicts) {
                $res = Invoke-MicCli $exe $c.Args
                $firstErr = ($res.Output -split "`r?`n" | Where-Object { $_ -match "error:" } | Select-Object -First 1)
                $log.Add("$($c.Name): [$($res.ExitCode)] $firstErr")
                if ($res.ExitCode -eq 0) {
                    throw "Expected $($c.Name) ($($c.Args -join ' ')) to fail"
                }
            }
        } finally {
            Restore-MicState $exe $initial.Output
            $restored = Invoke-MicCli $exe @("--config", $TestConfigFile, "--status")
            $log.Add("RESTORED: [$($restored.ExitCode)] $($restored.Output)")
            $proofPath = Join-Path $EvidenceDir "cli-proof.txt"
            $log | Set-Content $proofPath
        }

        Write-Host "CLI_PROOF_WRITTEN: $(Join-Path $EvidenceDir 'cli-proof.txt')"
    }

    "drive-config" {
        $exe = Get-ExePath
        Ensure-NoForeignInstance
        $log = New-Object System.Collections.Generic.List[string]
        $log.Add("FEATURE: config-persistence")
        $log.Add("TIMESTAMP: $(Get-Date -Format o)")

        # 1. Verify tray auto-creates default config.ini without persisting per-run --no-sound override
        Remove-Item -Force $TestConfigFile -ErrorAction SilentlyContinue
        $proc = Start-Process -FilePath $exe -ArgumentList @("--no-sound", "--config", $TestConfigFile) -PassThru
        Set-Content -Path $PidFile -Value $proc.Id
        try {
            $hwnd = [IntPtr]::Zero
            for ($i = 0; $i -lt 20; $i++) {
                Start-Sleep -Milliseconds 100
                $hwnd = [MicVerifyWin32]::FindWindow("MicToggleShiftZWindowClass", "Mic Toggle")
                if ($hwnd -ne [IntPtr]::Zero) { break }
            }
            if ($hwnd -eq [IntPtr]::Zero) { throw "Tray failed to start during drive-config." }

            $createdText = (Get-Content $TestConfigFile -Raw).Trim()
            $defaultsOk = ($createdText -match "hotkey\s*=\s*shift\+z") -and
                          ($createdText -match "sound_enabled\s*=\s*true") -and
                          ($createdText -match "mute_all_mics\s*=\s*true")
            $log.Add("DEFAULT_CREATE: exists=$(Test-Path $TestConfigFile) defaultsOk=$defaultsOk")
            if (-not $defaultsOk) {
                throw "Default config.ini missing expected defaults: $createdText"
            }

            [void][MicVerifyWin32]::PostMessage($hwnd, 0x0010, [IntPtr]0, [IntPtr]0)
            [void]$proc.WaitForExit(3000)
        } finally {
            if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force }
        }

        # 2. Verify UTF-8 BOM + semicolon hotkey + CLI override does NOT mutate file
        $bomBytes = [byte[]](0xEF, 0xBB, 0xBF) + [System.Text.Encoding]::UTF8.GetBytes("hotkey = ctrl+; ; comment`nsound_enabled = false`nmute_all_mics = false`n")
        [System.IO.File]::WriteAllBytes($BomConfigFile, $bomBytes)
        $beforeHash = (Get-FileHash $BomConfigFile -Algorithm SHA256).Hash

        $bomStatus = Invoke-MicCli $exe @("--config", $BomConfigFile, "--all-mics", "--status")
        $afterHash = (Get-FileHash $BomConfigFile -Algorithm SHA256).Hash
        $unchanged = ($beforeHash -eq $afterHash)
        $log.Add("BOM_CONFIG_LOAD: [$($bomStatus.ExitCode)] $($bomStatus.Output) FILE_UNCHANGED=$unchanged")
        if ($bomStatus.ExitCode -ne 0 -or -not $unchanged) {
            throw "BOM config load failed or mutated file (exit=$($bomStatus.ExitCode), unchanged=$unchanged)"
        }

        # 3. Verify unsafe --config paths are rejected
        $badPaths = @(
            @{ Name = "REJECT_UNC"; Value = "\\attacker\share\config.ini" },
            @{ Name = "REJECT_DEVICE"; Value = "\\.\C:\config.ini" },
            @{ Name = "REJECT_EMPTY"; Value = "   " }
        )
        foreach ($bp in $badPaths) {
            $res = Invoke-MicCli $exe @("--config", $bp.Value, "--status")
            $firstErr = ($res.Output -split "`r?`n" | Where-Object { $_ -match "error:" } | Select-Object -First 1)
            $log.Add("$($bp.Name): [$($res.ExitCode)] $firstErr")
            if ($res.ExitCode -eq 0) {
                throw "Expected $($bp.Name) ($($bp.Value)) to fail"
            }
        }

        $proofPath = Join-Path $EvidenceDir "config-proof.txt"
        $log | Set-Content $proofPath
        Write-Host "CONFIG_PROOF_WRITTEN: $proofPath"
    }

    "drive-tray" {
        $exe = Get-ExePath
        Ensure-NoForeignInstance
        $log = New-Object System.Collections.Generic.List[string]
        $log.Add("FEATURE: tray-interaction + single-instance-and-shutdown")
        $log.Add("TIMESTAMP: $(Get-Date -Format o)")

        $initial = Invoke-MicCli $exe @("--all-mics", "--status")
        $log.Add("INITIAL_MIC: [$($initial.ExitCode)] $($initial.Output)")
        if ($initial.ExitCode -ne 0) {
            $log | Set-Content (Join-Path $EvidenceDir "tray-proof.txt")
            throw "Cannot drive tray: no active microphone ($($initial.Output))."
        }

        # Use isolated test-config.ini so verification never mutates %APPDATA%\MicToggle\config.ini
        Remove-Item -Force $TestConfigFile -ErrorAction SilentlyContinue
        $proc = Start-Process -FilePath $exe -ArgumentList @("--no-sound", "--config", $TestConfigFile) -PassThru
        Set-Content -Path $PidFile -Value $proc.Id

        try {
            $hwnd = [IntPtr]::Zero
            for ($i = 0; $i -lt 20; $i++) {
                Start-Sleep -Milliseconds 100
                $hwnd = [MicVerifyWin32]::FindWindow("MicToggleShiftZWindowClass", "Mic Toggle")
                if ($hwnd -ne [IntPtr]::Zero) { break }
            }
            if ($hwnd -eq [IntPtr]::Zero) { throw "Tray window failed to initialize." }
            $log.Add("TRAY_READY: PID=$($proc.Id) HWND=$hwnd")

            # Verify default config.ini auto-created with mute_all_mics = true and sound_enabled = true
            $cfgExists = Test-Path $TestConfigFile
            $cfgText = if ($cfgExists) { (Get-Content $TestConfigFile -Raw).Trim() } else { "<missing>" }
            $log.Add("CONFIG_CREATED: exists=$cfgExists")
            if (-not $cfgExists -or $cfgText -notmatch "mute_all_mics\s*=\s*true" -or $cfgText -notmatch "sound_enabled\s*=\s*true") {
                throw "Expected default config.ini with mute_all_mics=true & sound_enabled=true, got: $cfgText"
            }

            # 1. Verify single-instance lock: second launch must exit cleanly with code 0
            $dup = Start-Process -FilePath $exe -ArgumentList @("--no-sound", "--config", $TestConfigFile) -PassThru
            $dupExited = $dup.WaitForExit(3000)
            $log.Add("DUPLICATE_LAUNCH: exited=$dupExited exitCode=$($dup.ExitCode)")
            if (-not $dupExited -or $dup.ExitCode -ne 0) {
                if (-not $dupExited) { Stop-Process -Id $dup.Id -Force }
                throw "Duplicate instance did not exit cleanly (exited=$dupExited, code=$($dup.ExitCode))."
            }

            # 2. Simulate tray left-click (WM_TRAY_ICON = 0x8001, WM_LBUTTONUP = 0x0202)
            [void][MicVerifyWin32]::PostMessage($hwnd, 0x8001, [IntPtr]1, [IntPtr]0x0202)
            Start-Sleep -Milliseconds 250
            $afterClick = Invoke-MicCli $exe @("--all-mics", "--status")
            $log.Add("AFTER_LEFT_CLICK: [$($afterClick.ExitCode)] $($afterClick.Output)")
            if ($afterClick.Output -eq $initial.Output) {
                throw "Tray left-click did not toggle mic state (stayed '$($afterClick.Output)')."
            }

            # 3. Simulate tray right-click (WM_RBUTTONUP = 0x0205) and verify no RefCell re-entrancy crash
            [void][MicVerifyWin32]::PostMessage($hwnd, 0x8001, [IntPtr]1, [IntPtr]0x0205)
            Start-Sleep -Milliseconds 300
            $aliveDuring = $null -ne (Get-Process -Id $proc.Id -ErrorAction SilentlyContinue)
            [void][MicVerifyWin32]::PostMessage($hwnd, 0x001F, [IntPtr]0, [IntPtr]0) # WM_CANCELMODE
            Start-Sleep -Milliseconds 200
            $aliveAfter = $null -ne (Get-Process -Id $proc.Id -ErrorAction SilentlyContinue)
            $log.Add("RIGHT_CLICK_MENU: aliveDuring=$aliveDuring aliveAfter=$aliveAfter")
            if (-not $aliveDuring -or -not $aliveAfter) {
                throw "Tray process crashed during right-click menu (during=$aliveDuring, after=$aliveAfter)."
            }

            # 4. Graceful shutdown via WM_CLOSE (0x0010 -> DestroyWindow -> WM_DESTROY teardown -> exit 0)
            [void][MicVerifyWin32]::PostMessage($hwnd, 0x0010, [IntPtr]0, [IntPtr]0)
            $closedCleanly = $proc.WaitForExit(3000)
            $log.Add("GRACEFUL_CLOSE: exited=$closedCleanly exitCode=$($proc.ExitCode)")
            if (-not $closedCleanly -or $proc.ExitCode -ne 0) {
                throw "Tray process did not exit cleanly on WM_CLOSE."
            }
        } finally {
            Restore-MicState $exe $initial.Output
            $restored = Invoke-MicCli $exe @("--all-mics", "--status")
            $log.Add("RESTORED_MIC: [$($restored.ExitCode)] $($restored.Output)")
            $proofPath = Join-Path $EvidenceDir "tray-proof.txt"
            $log | Set-Content $proofPath
        }

        Write-Host "TRAY_PROOF_WRITTEN: $(Join-Path $EvidenceDir 'tray-proof.txt')"
    }

    "cleanup" {
        $owned = Get-OwnedPid
        if ($null -ne $owned) {
            $p = Get-Process -Id $owned -ErrorAction SilentlyContinue
            if ($null -ne $p) {
                Stop-Process -Id $owned -Force
                Write-Host "STOPPED_OWNED_PID: $owned"
            }
            Remove-Item -Force $PidFile -ErrorAction SilentlyContinue
        } else {
            Write-Host "CLEANUP: no owned verification PID recorded"
        }
        Remove-Item -Force $TestConfigFile, $BomConfigFile -ErrorAction SilentlyContinue
        Write-Host "EVIDENCE_PRESERVED: $EvidenceDir"
    }
}
