# apkdroid one-click installer for Windows 11 (Google Android Emulator version).
# Double-click install.bat (it runs this). Safe to run again: finished steps are skipped.
# Downloads: Java runtime (~45 MB), Android SDK tools, the emulator, and an Android 14 Play Store image
# (about 1.5 to 2 GB in total), plus aapt2 and the emulator's hypervisor driver.
param([string]$ReleaseUrl = "")   # optional: direct URL of a prebuilt apkdroid.exe

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

# ---- run as administrator (needed to install the hypervisor driver) ----
$me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    $extra = ""
    if ($ReleaseUrl) { $extra = " -ReleaseUrl `"$ReleaseUrl`"" }
    Start-Process powershell -Verb RunAs -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`"$extra"
    exit
}

$root = Join-Path $env:LOCALAPPDATA "apkdroid"
$tools = Join-Path $root "tools"
$sdk = Join-Path $root "sdk"
$avd = Join-Path $root "avd"
$jdk = Join-Path $root "jdk"
$tmp = Join-Path $root "tmp"
New-Item -ItemType Directory -Force $tools, $sdk, $avd, $tmp | Out-Null

$img = "system-images;android-34;google_apis_playstore;x86_64"

function Say($m) { Write-Host "`n==> $m" -ForegroundColor Cyan }
function Download($url, $out) {
    & curl.exe -L --fail --retry 3 -o $out $url
    if ($LASTEXITCODE -ne 0) { throw "Download failed: $url" }
}
function Set-Ini($file, $pairs) {
    $lines = @(Get-Content $file)
    foreach ($k in $pairs.Keys) {
        $found = $false
        $lines = @($lines | ForEach-Object {
            if ($_ -match ("^" + [regex]::Escape($k) + "\s*=")) { $found = $true; "$k=$($pairs[$k])" } else { $_ }
        })
        if (-not $found) { $lines += "$k=$($pairs[$k])" }
    }
    Set-Content $file $lines -Encoding ASCII
}

try {
    # ---- 1. checks ----
    Say "Checking your PC"
    $free = (Get-PSDrive -Name $root.Substring(0, 1)).Free / 1GB
    if ($free -lt 15) { throw "Need at least 15 GB free on $($root.Substring(0,1)): (you have $([math]::Round($free,1)) GB)." }
    $cs = Get-CimInstance Win32_ComputerSystem
    $hvOn = [bool]$cs.HypervisorPresent
    if (-not $hvOn) {
        $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
        if (-not $cpu.VirtualizationFirmwareEnabled) {
            throw "Virtualization is OFF in your BIOS/UEFI. Restart, open BIOS, enable Intel VT-x / AMD SVM (often called 'Virtualization' or 'SVM Mode'), then run this again."
        }
    }
    $needRestart = $false
    if ($hvOn) {
        # Windows' own virtualization is running, so the emulator will use it (Windows Hypervisor Platform).
        Say "Enabling Windows Hypervisor Platform (if needed)"
        $feat = Get-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform
        if ($feat.State -ne "Enabled") {
            $r = Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform -NoRestart
            if ($r.RestartNeeded) { $needRestart = $true }
        }
    }

    # ---- 2. aapt2 (reads package name, app name and icon from an APK) ----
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

    # ---- 3. Java (needed by the SDK tools) ----
    if (-not (Test-Path "$jdk\bin\java.exe")) {
        Say "Downloading Java runtime (about 45 MB)"
        Download "https://api.adoptium.net/v3/binary/latest/17/ga/windows/x64/jre/hotspot/normal/eclipse" "$tmp\jre.zip"
        Expand-Archive "$tmp\jre.zip" "$tmp\jre" -Force
        $inner = Get-ChildItem "$tmp\jre" -Directory | Select-Object -First 1
        if (-not $inner) { throw "The Java download looked empty." }
        if (Test-Path $jdk) { Remove-Item $jdk -Recurse -Force }
        Move-Item $inner.FullName $jdk
    }
    $env:JAVA_HOME = $jdk
    $env:PATH = "$jdk\bin;" + $env:PATH
    $env:ANDROID_SDK_ROOT = $sdk
    $env:ANDROID_HOME = $sdk
    $env:ANDROID_AVD_HOME = $avd

    # ---- 4. Android command-line tools ----
    $sdkm = "$sdk\cmdline-tools\latest\bin\sdkmanager.bat"
    $avdm = "$sdk\cmdline-tools\latest\bin\avdmanager.bat"
    if (-not (Test-Path $sdkm)) {
        Say "Downloading Android SDK tools"
        $cands = @()
        try {
            $html = (Invoke-WebRequest "https://developer.android.com/studio" -UseBasicParsing).Content
            $m = [regex]::Match($html, 'commandlinetools-win-\d+_latest\.zip')
            if ($m.Success) { $cands += $m.Value }
        } catch { }
        $cands += "commandlinetools-win-11076708_latest.zip"
        $ok = $false
        foreach ($c in $cands) {
            try { Download "https://dl.google.com/android/repository/$c" "$tmp\clt.zip"; $ok = $true; break } catch { }
        }
        if (-not $ok) { throw "Could not download the Android command-line tools." }
        Expand-Archive "$tmp\clt.zip" "$tmp\clt" -Force
        New-Item -ItemType Directory -Force "$sdk\cmdline-tools" | Out-Null
        if (Test-Path "$sdk\cmdline-tools\latest") { Remove-Item "$sdk\cmdline-tools\latest" -Recurse -Force }
        Move-Item "$tmp\clt\cmdline-tools" "$sdk\cmdline-tools\latest"
    }

    # ---- 5. emulator + Play Store image (the big download) ----
    if (-not (Test-Path "$sdk\emulator\emulator.exe") -or -not (Test-Path "$sdk\system-images\android-34\google_apis_playstore\x86_64")) {
        Say "Accepting licenses and downloading the Android emulator and image (about 1.5 to 2 GB, please wait)"
        ("y`n" * 40) | & $sdkm "--sdk_root=$sdk" --licenses | Out-Null
        & $sdkm "--sdk_root=$sdk" "platform-tools" "emulator" $img
        if (-not (Test-Path "$sdk\emulator\emulator.exe")) { throw "The emulator did not download. Run install.bat again." }
    }

    # ---- 6. hypervisor driver (used when Windows' own virtualization is off) ----
    if (-not $hvOn) {
        $aehd = "$sdk\extras\google\Android_Emulator_Hypervisor_Driver\silent_install.bat"
        if (-not (Test-Path $aehd)) {
            Say "Downloading the emulator's hypervisor driver"
            try { & $sdkm "--sdk_root=$sdk" "extras;google;Android_Emulator_Hypervisor_Driver" } catch { Write-Host "Could not download the driver: $($_.Exception.Message)" -ForegroundColor Yellow }
        }
        if (Test-Path $aehd) {
            Say "Installing the hypervisor driver"
            & cmd.exe /c "`"$aehd`""
        } else {
            Write-Host "Hypervisor driver not available. If Android won't start, run install.bat again." -ForegroundColor Yellow
        }
    }

    # ---- 7. the Android device (AVD) ----
    if (-not (Test-Path "$avd\apkdroid.ini")) {
        Say "Creating the Android device"
        foreach ($dev in @("pixel_5", "pixel_6", "pixel")) {
            "no" | & $avdm create avd -n apkdroid -k $img -d $dev -f
            if ($LASTEXITCODE -eq 0 -and (Test-Path "$avd\apkdroid.ini")) { break }
        }
        if (-not (Test-Path "$avd\apkdroid.ini")) { throw "Could not create the Android device." }
    }
    $cfgIni = "$avd\apkdroid.avd\config.ini"
    if (Test-Path $cfgIni) {
        Set-Ini $cfgIni @{
            "hw.ramSize" = "4096"; "hw.cpu.ncore" = "4"
            "hw.lcd.width" = "1280"; "hw.lcd.height" = "720"; "hw.lcd.density" = "240"
            "hw.gpu.enabled" = "yes"; "hw.gpu.mode" = "auto"; "hw.keyboard" = "yes"
            "showDeviceFrame" = "no"; "skin.name" = "1280x720"; "skin.path" = "_no_skin"
            "disk.dataPartition.size" = "8G"; "hw.mainKeys" = "no"; "fastboot.forceColdBoot" = "no"
        }
    }

    # ---- 8. check that hardware acceleration works ----
    Say "Checking hardware acceleration"
    & "$sdk\emulator\emulator.exe" -accel-check

    # ---- 9. the apkdroid program itself ----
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

    # ---- 10. file association, start with Windows, Start menu entry, cleanup ----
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
    if (Test-Path "$root\vm") {
        Write-Host "You can delete the old folder $root\vm to free several GB (from the earlier version)."
    }
}
catch {
    Write-Host "`nFAILED: $($_.Exception.Message)" -ForegroundColor Red
}
Read-Host "`nPress Enter to close"
