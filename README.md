# apkdroid v4 (Google Android Emulator, GPU graphics, Play Store)

A full Android system on Windows 11, controlled from a tray icon.

- Click the tray icon: Android opens in a window. Minimize it or click the icon again:
  Android pauses and Windows carries on. Click again: it resumes instantly.
- Double-click an .apk: it installs, and a Start menu shortcut with the app's own icon
  appears under "Android Apps". Opening it shows Android and starts that app.
- Tray > Shut down Android: saves a snapshot (fast next start) and frees all its RAM.
- Android uses your PC's internet and your GPU (including integrated graphics).
- This is Android 14 with the Google Play Store, so you can sign in and install apps from it.
- Keyboard (while the Android window is in front): Esc = Back, F2 = Home, F3 = Recent apps.
  On-screen Back/Home/Recents buttons are turned on too. Also in the tray menu.
- Settings: `%LOCALAPPDATA%\apkdroid\config.txt` (RAM, CPUs, graphics mode, audio, idle shutdown).
  Tray > "Open settings".

## Update from the earlier versions
1. Replace the files in your GitHub repo with the ones in this zip (`src/main.rs`, `install.ps1`,
   `README.md`), wait for the green build, and download the new `apkdroid.exe`.
2. Put it next to `install.bat` and double-click `install.bat`. It downloads about 2 GB (Java,
   Android tools, the emulator and the Play Store image), installs the hypervisor driver, and
   creates the Android device. The first start of Android takes a minute or two.
3. Afterwards you can delete `%LOCALAPPDATA%\apkdroid\vm` (the old version's disk, several GB).

## Fresh install
1. Build `apkdroid.exe` with GitHub Actions and put it next to `install.bat`.
2. Double-click `install.bat` and restart if it asks.

## If the Android screen is black
Open settings and try `gpu=angle`, then `gpu=host`, then `gpu=swiftshader_indirect` (slow, CPU only),
one at a time (Shut down Android, then open it again).

## If Android does not start
Tray > "Open emulator log". The installer also prints a hardware-acceleration check.
Make sure virtualization is on in the BIOS. If you turned off Windows' hypervisor with
`bcdedit /set hypervisorlaunchtype off`, the emulator uses its own driver; if you turned it back on
(`auto`), it uses the Windows Hypervisor Platform instead.

## Not done yet
- Shared files and clipboard between Windows and Android.
- Some apps that only ship ARM code may not run; newer Android images translate many of them.
- The tray icon is the generic Windows one for now.
