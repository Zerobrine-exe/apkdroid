# apkdroid

Double-click an APK -> it installs -> the app appears in the Windows Start menu
under "Android Apps" -> open it and it runs in its own window.
Nothing runs in the background when no Android app is open.

## Install (Windows 11, needs internet, about 1 GB download, 15 GB free disk)

1. Get `apkdroid.exe` (the program itself). Easiest way, no Rust needed:
   - Create a free GitHub repo, upload this whole folder, open the **Actions** tab,
     run **build**, download the `apkdroid` artifact and unzip `apkdroid.exe`.
   - Put `apkdroid.exe` in this folder, next to `install.bat`.
   (If you already have Rust installed, skip this: the installer builds it for you.)
2. Double-click **install.bat**. It downloads and sets up everything by itself:
   Windows Hypervisor Platform, QEMU, scrcpy + adb, aapt2, Android-x86 9.0 image,
   then registers `.apk` files. If it says to restart, restart and run it again.
3. Run once: `%LOCALAPPDATA%\apkdroid\apkdroid.exe firstrun`
   An Android window opens. Turn on Developer options > USB debugging, tick
   "Always allow" on the prompt. It closes itself when done.
4. Right-click any `.apk` > Open with > apkdroid > Always. From then on, double-click an APK.

## If something fails
- "Virtualization is OFF": enable Intel VT-x / AMD SVM in BIOS.
- Android won't start from the saved snapshot: delete `%LOCALAPPDATA%\apkdroid\vm\has_snapshot`
  (it cold-boots, about 15-25 s).
- 3D games will lag (software graphics). Apps needing Google Play Services will not work.
