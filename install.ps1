# apkdroid one-click installer for Windows 11.
# Double-click install.bat (it runs this). Safe to run again: finished steps are skipped.
# Downloads: scrcpy (includes adb), aapt2, QEMU, and an Android-x86 9.0 disk image (~700 MB).
param([string]$ReleaseUrl = "")   # optional: direct URL of a prebuilt apkdroid.exe

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

# ---- run as administrator (needed once, to turn on the Windows hypervisor feature) ----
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
    if ($free -lt 15) { throw "Need at least 15 GB free on $($root.Substring(0,1)): (you have $([math]::Round($free,1)) GB)." }
    $cs = Get-CimInstance Win32_ComputerSystem
    if (-not $cs.HypervisorPresent) {
        $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
        if (-not $cpu.VirtualizationFirmwareEnabled) {
            throw "Virtualization is OFF in your BIOS/UEFI. Restart, open BIOS, enable Intel VT-x / AMD SVM (often called 'Virtualization' or 'SVM Mode'), then run this again."
        }
    }

    # ---- 2. Windows hypervisor feature ----
    Say "Enabling Windows Hypervisor Platform (if needed)"
    $needRestart = $false
    $feat = Get-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform
    if ($feat.State -ne "Enabled") {
        $r = Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform -NoRestart
        if ($r.RestartNeeded) { $needRestart = $true }
    }

    # ---- 3. scrcpy + adb ----
    if (-not (Test-Path "$tools\scrcpy.exe")) {
        Say "Downloading scrcpy (includes adb)"
        $rel = Invoke-RestMethod "https://api.github.com/repos/Genymobile/scrcpy/releases/latest" -Headers @{ "User-Agent" = "apkdroid" }
        $asset = $rel.assets | Where-Object { $_.name -match '^scrcpy-win64-.*\.zip$' } | Select-Object -First 1
        if (-not $asset) { throw "Could not find the scrcpy Windows download." }
        Download $asset.browser_download_url "$tmp\scrcpy.zip"
        Expand-Archive "$tmp\scrcpy.zip" "$tmp\scrcpy" -Force
        $inner = Get-ChildItem "$tmp\scrcpy" -Directory | Select-Object -First 1
        $src = if ($inner) { $inner.FullName } else { "$tmp\scrcpy" }
        Copy-Item "$src\*" $tools -Recurse -Force
    }

    # ---- 4. aapt2 (reads package name and app name from an APK) ----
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

    # ---- 5. QEMU ----
    $qemu = "$vm\qemu\qemu-system-x86_64.exe"
    if (-not (Test-Path $qemu)) {
        Say "Downloading QEMU"
        $page = (Invoke-WebRequest "https://qemu.weilnetz.de/w64/" -UseBasicParsing).Content
        $name = [regex]::Matches($page, 'qemu-w64-setup-\d{8}\.exe') | ForEach-Object { $_.Value } | Sort-Object -Unique -Descending | Select-Object -First 1
        if (-not $name) { throw "Could not find the QEMU installer on qemu.weilnetz.de." }
        Download "https://qemu.weilnetz.de/w64/$name" "$tmp\qemu-setup.exe"
        Say "Installing QEMU (silent)"
        Start-Process "$tmp\qemu-setup.exe" -ArgumentList "/S", "/D=$vm\qemu" -Wait
        if (-not (Test-Path $qemu)) { throw "QEMU did not install into $vm\qemu." }
    }

    # ---- 6. Android image ----
    if (-not (Test-Path "$vm\android.qcow2")) {
        Say "Downloading Android-x86 9.0 image (about 720 MB)"
        $z = "$tools\7zr.exe"
        if (-not (Test-Path $z)) { Download "https://www.7-zip.org/a/7zr.exe" $z }
        Download "https://sourceforge.net/projects/osboxes/files/v/vb/1-A-d/9.0/R2/andr-9.0-r2-VB-64bit.7z/download" "$tmp\android.7z"
        Say "Unpacking and converting the image (a few minutes)"
        & $z x "$tmp\android.7z" "-o$tmp\img" -y | Out-Null
        $vdi = Get-ChildItem "$tmp\img" -Recurse -Filter *.vdi | Select-Object -First 1
        if (-not $vdi) { throw "No .vdi file found inside the Android download." }
        & "$vm\qemu\qemu-img.exe" convert -f vdi -O qcow2 $vdi.FullName "$vm\android.qcow2"
        if ($LASTEXITCODE -ne 0) { throw "Image conversion failed." }
    }

    # ---- 7. the apkdroid program itself ----
    Say "Installing apkdroid"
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
        throw "apkdroid.exe not found. Put apkdroid.exe next to install.ps1 (see README: GitHub build), or run with -ReleaseUrl <link>, or install Rust and run again."
    }

    # QEMU needs SDL3.dll; scrcpy no longer used, but keep a copy if present.
    if ((Test-Path "$tools\SDL3.dll") -and -not (Test-Path "$vm\qemu\SDL3.dll")) {
        Copy-Item "$tools\SDL3.dll" "$vm\qemu\" -Force
    }

    # ---- 8. file association, start with tray, cleanup ----
    & $exe register
    Get-Process apkdroid -ErrorAction SilentlyContinue | Stop-Process -Force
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
    Write-Host "apkdroid is now in your tray (bottom-right, maybe under the ^ arrow). Right-click it > First-time setup (only needed once on a fresh install)."
}
catch {
    Write-Host "`nFAILED: $($_.Exception.Message)" -ForegroundColor Red
}
Read-Host "`nPress Enter to close"
