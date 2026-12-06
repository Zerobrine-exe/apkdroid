# apkdroid v3 (VirtualBox, GPU graphics)

A full Android system on Windows 11, controlled from a tray icon.

- Click the tray icon: Android opens in a window. Minimize it or click the icon again:
  Android pauses (0% CPU) and Windows carries on. Click again: it resumes instantly.
- Double-click an .apk: it installs, and a Start menu shortcut with the app's own icon
  appears under "Android Apps". Opening it shows Android and starts that app.
- Tray > Shut down Android: saves state to disk and frees all its RAM.
- Android uses your PC's internet. Settings are in `%LOCALAPPDATA%\apkdroid\config.txt`
  (RAM, CPUs, video memory, graphics, 3D on/off, audio). Default: 4 GB RAM, all your CPU threads,
  GPU graphics on. Tray > "Open settings" edits it.

## Update from the QEMU version (you already ran install.bat before)
1. Replace the files in your GitHub repo with the ones in this zip (at least `src/main.rs`),
   wait for the green build, and download the new `apkdroid.exe`.
2. Put it next to `install.bat` and double-click `install.bat` again. It downloads and installs
   VirtualBox, and converts your existing Android disk (USB debugging stays on). No re-setup.
3. Click the tray icon.

## Fresh install
1. Build `apkdroid.exe` with GitHub Actions and put it next to `install.bat`.
2. Double-click `install.bat`, restart if it asks.
3. Right-click the tray icon > First-time setup. Turn on Developer options > USB debugging
   in the Android window and tick "Always allow".

## If the Android screen is black or garbled
Open settings and try, one at a time (then Shut down Android and open it again):
1. `accel3d=off`
2. `graphics=vboxvga` with `accel3d=off`

## Not done yet
- Keyboard shortcuts (switch to Android / back), shared files and clipboard.
- Play Store: install a store APK yourself; a plain Android-x86 image has no Google services.
- Apps that only ship ARM code may not run on this x86 image.
- The tray icon is the generic Windows one for now.
- If something fails, tray > Open log.
