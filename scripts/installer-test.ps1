<#
  End-to-end test of the Brisk installer and uninstaller, run on a real Windows machine (CI).

  It installs Brisk, starts it, plants the kinds of traces a signed-in user accumulates (saved sign-in,
  start-with-Windows entry, settings and cached messages, notification/tray records), then checks:
    1. updates keep everything                  (so upgrading never signs anyone out)
    2. "keep my data" uninstall keeps data      (the person's choice is honoured)
    3. full uninstall leaves NOTHING of Brisk   (files, shortcuts, registry, credentials, processes)
    4. look-alike data from OTHER programs survives untouched (no collateral damage)

  Usage: pwsh scripts/installer-test.ps1 -Installer path\to\Brisk_x.y.z_x64-setup.exe
#>
param([Parameter(Mandatory = $true)][string]$Installer)
$ErrorActionPreference = 'Stop'
$Installer = (Resolve-Path $Installer).Path

$id       = 'com.thedressoutlet.brisk'
$exeName  = 'brisk-app'
$uninstKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Brisk'
$runKey   = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$notifKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\$id"
$trayRoot = 'HKCU:\Control Panel\NotifyIconSettings'
$muiKey   = 'HKCU:\Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache'
$roaming  = Join-Path $env:APPDATA $id
$local    = Join-Path $env:LOCALAPPDATA $id
$startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Brisk.lnk'
$desktop  = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Brisk.lnk'

# things that belong to some OTHER program and must survive every uninstall
$decoyDir   = Join-Path $env:APPDATA 'com.other.app'
$decoyTray  = "$trayRoot\888888881"
$decoyMuiName = 'C:\Other\other.exe.FriendlyAppName'

$script:fail = 0
function Check([string]$name, [bool]$ok, [string]$detail = '') {
  if ($ok) { Write-Host "  [PASS] $name" } else { Write-Host "  [FAIL] $name $detail"; $script:fail++ }
}
function Section([string]$t) { Write-Host ""; Write-Host "=== $t ===" }

function CredExists([string]$target) {
  $list = (cmdkey /list | Out-String)
  return ($list -match [regex]::Escape($target))
}

function Install([string[]]$extra = @()) {
  $p = Start-Process -FilePath $Installer -ArgumentList (@('/S') + $extra) -Wait -PassThru
  return $p.ExitCode
}

function InstallDir() {
  $u = Get-ItemProperty $uninstKey -ErrorAction SilentlyContinue
  if ($null -eq $u) { return $null }
  return ([string]$u.InstallLocation).Trim('"')
}

function Seed([string]$exe) {
  New-Item -ItemType Directory -Force $roaming | Out-Null
  'x' | Set-Content (Join-Path $roaming 'T1.db')
  '{"C1":"muted"}' | Set-Content (Join-Path $roaming 'T1.muted.json')
  '{}' | Set-Content (Join-Path $roaming 'T1.settings.json')
  cmdkey /generic:user.brisk /user:user /pass:xoxp-test | Out-Null
  cmdkey /generic:app.brisk /user:app /pass:xapp-test | Out-Null
  New-ItemProperty -Path $runKey -Name 'Brisk' -Value "`"$exe`" --minimized" -Force | Out-Null
  New-Item -Path $notifKey -Force | Out-Null
  New-ItemProperty -Path $notifKey -Name 'ShowInActionCenter' -Value 1 -PropertyType DWord -Force | Out-Null
  New-Item -Path "$trayRoot\777777771" -Force | Out-Null
  New-ItemProperty -Path "$trayRoot\777777771" -Name 'ExecutablePath' -Value $exe -Force | Out-Null
  New-Item -Path $muiKey -Force | Out-Null
  New-ItemProperty -Path $muiKey -Name "$exe.FriendlyAppName" -Value 'Brisk' -Force | Out-Null
}

function SeedDecoys() {
  New-Item -ItemType Directory -Force $decoyDir | Out-Null
  'keep me' | Set-Content (Join-Path $decoyDir 'data.txt')
  cmdkey /generic:other.app /user:u /pass:p | Out-Null
  New-ItemProperty -Path $runKey -Name 'OtherApp' -Value 'C:\Other\other.exe' -Force | Out-Null
  New-Item -Path $decoyTray -Force | Out-Null
  New-ItemProperty -Path $decoyTray -Name 'ExecutablePath' -Value 'C:\Other\other.exe' -Force | Out-Null
  New-Item -Path $muiKey -Force | Out-Null
  New-ItemProperty -Path $muiKey -Name $decoyMuiName -Value 'Other' -Force | Out-Null
}

function DecoysSurvive([string]$when) {
  Check "other programs' folder survives ($when)"            (Test-Path (Join-Path $decoyDir 'data.txt'))
  Check "other programs' saved credential survives ($when)"  (CredExists 'other.app')
  Check "other programs' Run entry survives ($when)"         ($null -ne (Get-ItemProperty $runKey -Name 'OtherApp' -ErrorAction SilentlyContinue))
  Check "other programs' tray record survives ($when)"       (Test-Path $decoyTray)
  Check "other programs' MuiCache value survives ($when)"    ($null -ne (Get-ItemProperty $muiKey -Name $decoyMuiName -ErrorAction SilentlyContinue))
}

function RemoveDecoys() {
  Remove-Item -Recurse -Force $decoyDir -ErrorAction SilentlyContinue
  cmdkey /delete:other.app 2>$null | Out-Null
  Remove-ItemProperty -Path $runKey -Name 'OtherApp' -ErrorAction SilentlyContinue
  Remove-Item -Path $decoyTray -Recurse -Force -ErrorAction SilentlyContinue
  Remove-ItemProperty -Path $muiKey -Name $decoyMuiName -ErrorAction SilentlyContinue
}

function DataPresent() {
  return ((Test-Path (Join-Path $roaming 'T1.db')) -and (CredExists 'user.brisk') -and (CredExists 'app.brisk') -and
          ($null -ne (Get-ItemProperty $runKey -Name 'Brisk' -ErrorAction SilentlyContinue)))
}

function RunUninstaller([string]$dir, [string]$flags) {
  # Not run in place (_?=): this is the real path, where uninstall.exe copies itself to %TEMP% and
  # relaunches, so we wait for the install folder to disappear.
  $un = Join-Path $dir 'uninstall.exe'
  Start-Process -FilePath $un -ArgumentList $flags | Out-Null
  for ($i = 0; $i -lt 180; $i++) { if (-not (Test-Path $dir)) { break }; Start-Sleep 1 }
  Start-Sleep 4   # let the temporary uninstaller finish its last steps
}

# registry text search (key names, value names and data); returns matching lines
function RegHits() {
  $hits = New-Object System.Collections.Generic.List[string]
  foreach ($pat in @('brisk', 'thedressoutlet', 'Dress Outlet')) {
    foreach ($root in @('HKCU')) {
      $out = & reg.exe query $root /s /f $pat 2>$null
      foreach ($l in $out) { if ($l -and ($l -notmatch '^End of search') -and ($l -notmatch '^\s*$')) { $hits.Add($l.Trim()) } }
    }
  }
  return ($hits | Sort-Object -Unique)
}

function FileHits() {
  $roots = @($env:LOCALAPPDATA, $env:APPDATA, $env:TEMP, [Environment]::GetFolderPath('Desktop'), (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu'))
  $found = @()
  foreach ($r in $roots) {
    if (Test-Path $r) {
      $found += Get-ChildItem -Path $r -Recurse -Force -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match 'brisk' -or $_.Name -match [regex]::Escape($id) } | ForEach-Object { $_.FullName }
    }
  }
  return $found
}

function WaitForFile([string]$path, [int]$seconds) {
  for ($i = 0; $i -lt $seconds; $i++) { if (Test-Path $path) { return $true }; Start-Sleep 1 }
  return (Test-Path $path)
}

# ------------------------------------------------------------------------------------------------
Section 'Baseline (nothing of Brisk should exist before we start)'
$regBefore  = @(RegHits)
$fileBefore = @(FileHits)
Check 'no Brisk registry entries before install' ($regBefore.Count -eq 0) ($regBefore -join '; ')
Check 'no Brisk files before install' ($fileBefore.Count -eq 0) ($fileBefore -join '; ')
SeedDecoys

Section '1. Install (silent, per-user, no administrator)'
$code = Install
Check 'installer exits 0' ($code -eq 0) "exit code $code"
$dir = InstallDir
Check 'Apps & features entry exists' ($null -ne $dir)
if ($null -eq $dir) { Write-Host 'Cannot continue without an install.'; exit 1 }
$exe = Join-Path $dir "$exeName.exe"
$u = Get-ItemProperty $uninstKey
Check 'installed inside the user profile' ($dir -like "$env:LOCALAPPDATA*") $dir
Check 'program file present'            (Test-Path $exe)
Check 'uninstaller present'             (Test-Path (Join-Path $dir 'uninstall.exe'))
Check 'Start menu shortcut created'     (Test-Path $startMenu)
Check 'desktop shortcut created'        (Test-Path $desktop)
Check 'publisher shown in Apps'         ($u.Publisher -eq 'The Dress Outlet') ([string]$u.Publisher)
Check 'Apps "Uninstall" ticks delete-my-data by default' ([string]$u.UninstallString -match '/DELETEAPPDATA') ([string]$u.UninstallString)
Check 'quiet uninstall (winget) deletes data too' (([string]$u.QuietUninstallString -match '/S') -and ([string]$u.QuietUninstallString -match '/DELETEAPPDATA')) ([string]$u.QuietUninstallString)

Section '2. The app starts, runs once, and creates its web profile'
$app = Start-Process -FilePath $exe -ArgumentList '--minimized' -PassThru
$profile = Join-Path $local 'EBWebView'
Check 'web view profile is created' (WaitForFile $profile 40) $profile
Check 'app is running' (-not $app.HasExited)
$second = Start-Process -FilePath $exe -PassThru
$null = $second.WaitForExit(20000)
Check 'a second launch hands over to the running copy' ($second.HasExited)
Check 'still exactly one Brisk process' (@(Get-Process -Name $exeName -ErrorAction SilentlyContinue).Count -eq 1)

Section '3. Plant what a signed-in user accumulates'
Seed $exe
Check 'seeded data is in place' (DataPresent)

Section '4. Update keeps everything (installer /UPDATE, app still running)'
$code = Install @('/UPDATE')
Check 'update exits 0' ($code -eq 0) "exit code $code"
Start-Sleep 2
Check 'running app was closed so files could be replaced' (@(Get-Process -Name $exeName -ErrorAction SilentlyContinue).Count -eq 0)
Check 'program still installed'  (Test-Path $exe)
Check 'settings + cache + sign-in + autostart all kept' (DataPresent)
Check 'shortcuts still there' ((Test-Path $startMenu) -and (Test-Path $desktop))

Section '5. Uninstaller in update mode keeps everything (path the reinstall screen uses)'
$null = Start-Process -FilePath (Join-Path $dir 'uninstall.exe') -ArgumentList "/S /UPDATE _?=$dir" -Wait -PassThru
Check 'data kept by uninstall /UPDATE' (DataPresent)
Check 'notification + tray records kept by uninstall /UPDATE' ((Test-Path $notifKey) -and (Test-Path "$trayRoot\777777771"))
$code = Install
Check 'reinstall after that works' ($code -eq 0 -and (Test-Path $exe)) "exit code $code"
$dir = InstallDir; $exe = Join-Path $dir "$exeName.exe"

Section '6. "Keep my data" uninstall: program goes, the person''s data stays'
$app = Start-Process -FilePath $exe -ArgumentList '--minimized' -PassThru
Start-Sleep 8
RunUninstaller $dir '/S'
Check 'program folder removed'  (-not (Test-Path $dir))
Check 'no Brisk process left'   (@(Get-Process -Name $exeName -ErrorAction SilentlyContinue).Count -eq 0)
Check 'Apps entry removed'      (-not (Test-Path $uninstKey))
Check 'shortcuts removed'       ((-not (Test-Path $startMenu)) -and (-not (Test-Path $desktop)))
Check 'data and sign-in kept because the person chose to keep them' (DataPresent)
DecoysSurvive 'keep-data uninstall'

Section '7. Reinstall finds the data, then a FULL uninstall (Settings > Apps > Uninstall)'
$code = Install
Check 'reinstall exits 0' ($code -eq 0) "exit code $code"
$dir = InstallDir; $exe = Join-Path $dir "$exeName.exe"
Check 'data still there after reinstall' (DataPresent)
$app = Start-Process -FilePath $exe -ArgumentList '--minimized' -PassThru     # running, as it normally is
Start-Sleep 10
Check 'app is running before uninstall' (-not $app.HasExited)
$quiet = [string](Get-ItemProperty $uninstKey).QuietUninstallString
Invoke-Expression "& $quiet"
for ($i = 0; $i -lt 180; $i++) { if (-not (Test-Path $dir)) { break }; Start-Sleep 1 }
Start-Sleep 5

Section '8. After a full uninstall nothing of Brisk remains'
Check 'running app was closed'                 (@(Get-Process -Name $exeName -ErrorAction SilentlyContinue).Count -eq 0)
Check 'program folder gone'                    (-not (Test-Path $dir)) $dir
Check 'Apps & features entry gone'             (-not (Test-Path $uninstKey))
Check 'install-location key gone'              (-not (Test-Path 'HKCU:\Software\The Dress Outlet'))
Check 'Start menu + desktop shortcuts gone'    ((-not (Test-Path $startMenu)) -and (-not (Test-Path $desktop)))
Check 'settings and cached messages gone'      (-not (Test-Path $roaming)) $roaming
Check 'web view profile gone'                  (-not (Test-Path $local)) $local
Check 'saved Slack sign-in gone (user token)'  (-not (CredExists 'user.brisk'))
Check 'saved Slack sign-in gone (app token)'   (-not (CredExists 'app.brisk'))
Check 'start-with-Windows entry gone'          ($null -eq (Get-ItemProperty $runKey -Name 'Brisk' -ErrorAction SilentlyContinue))
Check 'notification settings record gone'      (-not (Test-Path $notifKey))
Check 'tray-icon record gone'                  (-not (Test-Path "$trayRoot\777777771"))
Check 'cached program name gone'               ($null -eq (Get-ItemProperty $muiKey -Name "$exe.FriendlyAppName" -ErrorAction SilentlyContinue))
$pending = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager' -Name PendingFileRenameOperations -ErrorAction SilentlyContinue).PendingFileRenameOperations
Check 'nothing left to be deleted at next restart' (-not ($pending -match 'brisk|com\.thedressoutlet'))
DecoysSurvive 'full uninstall'

Section '9. Sweep: no Brisk-named file or registry entry anywhere we can look'
$regAfter  = @(RegHits)
$fileAfter = @(FileHits)
Check 'no Brisk registry entries (HKCU, searched by name, value and data)' ($regAfter.Count -eq 0) ("`n    " + ($regAfter -join "`n    "))
Check 'no Brisk files (AppData, Temp, Desktop, Start menu)' ($fileAfter.Count -eq 0) ("`n    " + ($fileAfter -join "`n    "))

RemoveDecoys
Write-Host ""
if ($script:fail -gt 0) { Write-Host "FAILED: $($script:fail) check(s) failed"; exit 1 }
Write-Host 'All installer checks passed.'
