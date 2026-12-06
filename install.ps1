# apkdroid one-click installer for Windows 11 (VirtualBox version).
# Double-click install.bat (it runs this). Safe to run again: finished steps are skipped.
# Downloads: adb (inside scrcpy zip), aapt2, VirtualBox, and an Android-x86 9.0 disk (~720 MB) if you
# don't already have one from an earlier version (an existing disk is converted, keeping your settings).
param([string]$ReleaseUrl = "")   # optional: direct URL of a prebuilt apkdroid.exe

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

# ---- run as administrator (needed to enable Windows features and install VirtualBox) ----
$me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    $extra = ""
    if ($ReleaseUrl) { $extra = " -ReleaseUrl `"$ReleaseUrl`"" }
    Start-Process powershell -Verb RunAs -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`"$extra"
    exit
}

$root = Join-Path $env:LOCALAPPDATA "apkdroid"
$tools = Join-Path $root "tools"
$vm = Join-Path $root "vm"
$tmp = Join-Path $root "tmp"
New-Item -ItemType Directory -Force $tools, $vm, $tmp | Out-Null

function Say($m) { Write-Host "`n==> $m" -ForegroundColor Cyan }
function Download($url, $out) {
    & curl.exe -L --fail --retry 3 -o $out $url
    if ($LASTEXITCODE -ne 0) { throw "Download failed: $url" }
}

try {
    # ---- 1. checks ----
    Say "Checking your PC"
    $free = (Get-PSDrive -Name $root.Substring(0, 1)).Free / 1GB
    if ($free -lt 10) { throw "Need at least 10 GB free on $($root.Substring(0,1)): (you have $([math]::Round($free,1)) GB)." }
    $cs = Get-CimInstance Win32_ComputerSystem
    if (-not $cs.HypervisorPresent) {
        $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
        if (-not $cpu.VirtualizationFirmwareEnabled) {
            throw "Virtualization is OFF in your BIOS/UEFI. Restart, open BIOS, enable Intel VT-x / AMD SVM (often called 'Virtualization' or 'SVM Mode'), then run this again."
        }
    }

    # ---- 2. Windows hypervisor feature (VirtualBox uses it when Windows' own virtualization is on) ----
    Say "Enabling Windows Hypervisor Platform (if needed)"
    $needRestart = $false
    $feat = Get-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform
    if ($feat.State -ne "Enabled") {
        $r = Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform -NoRestart
        if ($r.RestartNeeded) { $needRestart = $true }
    }

    # ---- 3. adb (comes inside the scrcpy zip) ----
    if (-not (Test-Path "$tools\adb.exe")) {
        Say "Downloading adb"
        $rel = Invoke-RestMethod "https://api.github.com/repos/Genymobile/scrcpy/releases/latest" -Headers @{ "User-Agent" = "apkdroid" }
        $asset = $rel.assets | Where-Object { $_.name -match '^scrcpy-win64-.*\.zip$' } | Select-Object -First 1
        if (-not $asset) { throw "Could not find the adb download." }
        Download $asset.browser_download_url "$tmp\scrcpy.zip"
        Expand-Archive "$tmp\scrcpy.zip" "$tmp\scrcpy" -Force
        $inner = Get-ChildItem "$tmp\scrcpy" -Directory | Select-Object -First 1
        $src = if ($inner) { $inner.FullName } else { "$tmp\scrcpy" }
        Copy-Item "$src\*" $tools -Recurse -Force
    }

    # ---- 4. aapt2 (reads package name, app name and icon from an APK) ----
    if (-not (Test-Path "$tools\aapt2.exe")) {
        Say "Downloading aapt2"
        $base = "https://dl.google.com/android/maven2/com/android/tools/build/aapt2"
        [xml]$meta = (Invoke-WebRequest "$base/maven-metadata.xml" -UseBasicParsing).Content
        $ver = $meta.metadata.versioning.release
        if (-not $ver) { $ver = ($meta.metadata.versioning.versions.version | Select-Object -Last 1) }
        Download "$base/$ver/aapt2-$ver-windows.jar" "$tmp\aapt2.zip"
        Expand-Archive "$tmp\aapt2.zip" "$tmp\aapt2" -Force
        Copy-Item (Get-ChildItem "$tmp\aapt2" -Recurse -Filter aapt2.exe | Select-Object -First 1).FullName "$tools\aapt2.exe" -Force
    }

    # ---- 5. VirtualBox ----
    $vbm = Join-Path $env:ProgramFiles "Oracle\VirtualBox\VBoxManage.exe"
    if (-not (Test-Path $vbm)) {
        Say "Downloading VirtualBox (about 100 MB)"
        $ver = (Invoke-WebRequest "https://download.virtualbox.org/virtualbox/LATEST.TXT" -UseBasicParsing).Content.Trim()
        $page = (Invoke-WebRequest "https://download.virtualbox.org/virtualbox/$ver/" -UseBasicParsing).Content
        $name = [regex]::Matches($page, 'VirtualBox-[\d\.]+-\d+-Win\.exe') | ForEach-Object { $_.Value } | Select-Object -First 1
        if (-not $name) { throw "Could not find the VirtualBox installer for version $ver." }
        Download "https://download.virtualbox.org/virtualbox/$ver/$name" "$tmp\vbox-setup.exe"
        Say "Installing VirtualBox (silent; your network may drop for a few seconds)"
        $p = Start-Process "$tmp\vbox-setup.exe" -Wait -PassThru -ArgumentList "--silent", "--ignore-reboot", "--msiparams", "REBOOT=ReallySuppress", "VBOX_INSTALLDESKTOPSHORTCUT=0", "VBOX_INSTALLQUICKLAUNCHSHORTCUT=0", "VBOX_START=0"
        if (-not (Test-Path $vbm)) { throw "VirtualBox did not install (exit code $($p.ExitCode)). Install it yourself from virtualbox.org, then run this again." }
    }

    # ---- 6. Android disk ----
    if (-not (Test-Path "$vm\android.vdi")) {
        $qimg = "$vm\qemu\qemu-img.exe"
        if ((Test-Path "$vm\android.qcow2") -and (Test-Path $qimg)) {
            Say "Converting your existing Android disk (keeps USB debugging already turned on)"
            & $qimg convert -f qcow2 -O vdi "$vm\android.qcow2" "$vm\android.vdi"
            if ($LASTEXITCODE -ne 0) { Remove-Item "$vm\android.vdi" -Force -ErrorAction SilentlyContinue; throw "Disk conversion failed." }
        } else {
            Say "Downloading Android-x86 9.0 image (about 720 MB)"
            $z = "$tools\7zr.exe"
            if (-not (Test-Path $z)) { Download "https://www.7-zip.org/a/7zr.exe" $z }
            Download "https://sourceforge.net/projects/osboxes/files/v/vb/1-A-d/9.0/R2/andr-9.0-r2-VB-64bit.7z/download" "$tmp\android.7z"
            Say "Unpacking the image (a few minutes)"
            & $z x "$tmp\android.7z" "-o$tmp\img" -y | Out-Null
            $vdi = Get-ChildItem "$tmp\img" -Recurse -Filter *.vdi | Select-Object -First 1
            if (-not $vdi) { throw "No .vdi file found inside the Android download." }
            Move-Item $vdi.FullName "$vm\android.vdi" -Force
        }
    }

    # ---- 7. the apkdroid program itself ----
    Say "Installing apkdroid"
    Get-Process apkdroid -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Seconds 1
    $exe = Join-Path $root "apkdroid.exe"
    $local = Join-Path $PSScriptRoot "apkdroid.exe"
    if (Test-Path $local) {
        Copy-Item $local $exe -Force
    } elseif ($ReleaseUrl) {
        Download $ReleaseUrl $exe
    } elseif ((Get-Command cargo -ErrorAction SilentlyContinue) -and (Test-Path (Join-Path $PSScriptRoot "Cargo.toml"))) {
        Push-Location $PSScriptRoot
        cargo build --release
        Pop-Location
        Copy-Item (Join-Path $PSScriptRoot "target\release\apkdroid.exe") $exe -Force
    } else {
        throw "apkdroid.exe not found. Put the new apkdroid.exe next to install.ps1 (see README: GitHub build), or run with -ReleaseUrl <link>, or install Rust and run again."
    }

    # ---- 8. file association, start with Windows, Start menu entry, cleanup ----
    & $exe register
    $startup = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Startup"
    $s = (New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $startup "apkdroid.lnk"))
    $s.TargetPath = $exe
    $s.Save()
    $menu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Android Apps"
    New-Item -ItemType Directory -Force $menu | Out-Null
    $s = (New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $menu "Android.lnk"))
    $s.TargetPath = $exe
    $s.Save()
    Start-Process $exe
    Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue

    Write-Host "`nInstalled to $root" -ForegroundColor Green
    if ($needRestart) {
        Write-Host "RESTART your PC now (Windows needs it once to finish enabling virtualization)." -ForegroundColor Yellow
    }
    Write-Host "apkdroid is now in your tray (bottom-right, maybe under the ^ arrow). Click it to open Android."
    Write-Host "Fresh install only: right-click the tray icon > First-time setup (turns on USB debugging)."
}
catch {
    Write-Host "`nFAILED: $($_.Exception.Message)" -ForegroundColor Red
}
Read-Host "`nPress Enter to close"
