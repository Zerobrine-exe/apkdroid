// apkdroid v4: Google's Android Emulator (GPU graphics, Play Store) controlled from a tray icon.
//
//  - Tray icon: left-click = show/hide Android. Hiding (or minimizing) PAUSES Android.
//  - Double-click an .apk: installs it, adds a Start menu shortcut with the app's own icon.
//  - Start menu shortcut: shows the Android window and opens that app.
//  - "Shut down Android" saves a snapshot (fast next start) and frees all its RAM.
//  - Esc = Back, F2 = Home, F3 = Recent apps while the Android window is in front.
//
// Files (created by install.ps1) in %LOCALAPPDATA%\apkdroid:
//   apkdroid.exe, config.txt (RAM/CPU/graphics), apkdroid.log, emulator.log
//   sdk\ (emulator, platform-tools, Android system image), avd\ (the Android device), tools\aapt2.exe
//
// Command line (used by shortcuts and the .apk association):
//   apkdroid.exe                 start the tray (or show Android if already running)
//   apkdroid.exe install <apk>   install an APK
//   apkdroid.exe app <package>   open an installed app
//   apkdroid.exe register        add "Open with apkdroid" for .apk files

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const VM_NAME: &str = "apkdroid"; // also the AVD name; used to find the emulator window
const EMU_PORT: &str = "5554";
const EMU_SERIAL: &str = "emulator-5554";
const CTRL_ADDR: &str = "127.0.0.1:47800";

const DEFAULT_CFG: &str = "# apkdroid settings. Changes apply the next time Android starts\n\
# (tray > Shut down Android, then open it again).\n\
ram_mb=4096\n\
cpus=auto\n\
# gpu: auto (uses your GPU, default), host, angle, swiftshader_indirect (CPU, slow; use if the screen is black)\n\
gpu=auto\n\
audio=on\n\
auto_shutdown_minutes=30\n";

static OP: Mutex<()> = Mutex::new(());
static CHILD: Mutex<Option<Child>> = Mutex::new(None);
static PAUSED: AtomicBool = AtomicBool::new(false);
static SHOWN: AtomicBool = AtomicBool::new(false);
static LIVE: AtomicBool = AtomicBool::new(false);
static PAUSED_AT: Mutex<Option<Instant>> = Mutex::new(None);

// ---------------------------------------------------------------- helpers

fn base() -> PathBuf {
    env::current_exe().unwrap().parent().unwrap().to_path_buf()
}

fn log(msg: &str) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(base().join("apkdroid.log")) {
        let _ = writeln!(f, "[{}] {}", secs, msg);
    }
}

fn no_window(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

fn run_out(cmd: &mut Command) -> String {
    match no_window(cmd).stdin(Stdio::null()).output() {
        Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
        Err(e) => {
            log(&format!("command failed: {}", e));
            String::new()
        }
    }
}

fn sdk() -> PathBuf {
    base().join("sdk")
}
fn emulator_exe() -> PathBuf {
    sdk().join("emulator").join("emulator.exe")
}
fn adb_exe() -> PathBuf {
    let p = sdk().join("platform-tools").join("adb.exe");
    if p.exists() {
        p
    } else {
        base().join("tools").join("adb.exe")
    }
}
fn adb(args: &[&str]) -> String {
    let mut c = Command::new(adb_exe());
    c.args(["-s", EMU_SERIAL]).args(args);
    run_out(&mut c)
}
// Emulator console commands, e.g. adb_emu(&["avd", "stop"]). adb handles the console login.
fn adb_emu(args: &[&str]) -> String {
    let mut a: Vec<&str> = vec!["emu"];
    a.extend_from_slice(args);
    adb(&a)
}

fn ps_quote(s: &str) -> String {
    s.replace('\'', "''")
}

// ---------------------------------------------------------------- config

struct Cfg {
    ram_mb: u32,
    cpus: u32,
    gpu: String,
    audio: bool,
    auto_shutdown_min: u64,
}

fn load_cfg() -> Cfg {
    let p = base().join("config.txt");
    let needs_default = match fs::read_to_string(&p) {
        Ok(t) => !t.contains("gpu="), // missing, or written by an older version
        Err(_) => true,
    };
    if needs_default {
        let _ = fs::write(&p, DEFAULT_CFG);
    }
    let text = fs::read_to_string(&p).unwrap_or_else(|_| DEFAULT_CFG.to_string());
    let get = |key: &str| -> Option<String> {
        text.lines()
            .map(|l| l.trim())
            .filter(|l| !l.starts_with('#'))
            .find_map(|l| l.strip_prefix(&format!("{}=", key)).map(|v| v.trim().to_string()))
    };
    let logical = thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(2);
    let cpus = match get("cpus").as_deref() {
        None | Some("auto") => logical.clamp(2, 4),
        Some(v) => v.parse().unwrap_or(2).max(1),
    };
    Cfg {
        ram_mb: get("ram_mb").and_then(|v| v.parse().ok()).unwrap_or(4096).clamp(1536, 8192),
        cpus,
        gpu: get("gpu").unwrap_or_else(|| "auto".into()),
        audio: get("audio").map(|v| v != "off").unwrap_or(true),
        auto_shutdown_min: get("auto_shutdown_minutes").and_then(|v| v.parse().ok()).unwrap_or(30),
    }
}

// ---------------------------------------------------------------- emulator control

fn vm_alive() -> bool {
    let mut g = CHILD.lock().unwrap_or_else(|e| e.into_inner());
    match g.as_mut() {
        Some(c) => matches!(c.try_wait(), Ok(None)),
        None => false,
    }
}

fn spawn_emulator(cfg: &Cfg) -> Result<(), String> {
    let exe = emulator_exe();
    if !exe.exists() || !base().join("avd").join("apkdroid.ini").exists() {
        return Err("Android is not installed yet. Run install.bat again.".into());
    }
    let ram = cfg.ram_mb.to_string();
    let cpus = cfg.cpus.to_string();
    let mut c = Command::new(exe);
    c.args([
        "-avd", VM_NAME, "-port", EMU_PORT, "-memory", &ram, "-cores", &cpus, "-gpu", &cfg.gpu, "-no-boot-anim",
        "-netdelay", "none", "-netspeed", "full",
    ]);
    if !cfg.audio {
        c.arg("-no-audio");
    }
    c.env("ANDROID_SDK_ROOT", sdk())
        .env("ANDROID_HOME", sdk())
        .env("ANDROID_AVD_HOME", base().join("avd"));
    no_window(&mut c).stdin(Stdio::null());
    match fs::File::create(base().join("emulator.log")) {
        Ok(f) => {
            if let Ok(f2) = f.try_clone() {
                c.stdout(Stdio::from(f2));
            }
            c.stderr(Stdio::from(f));
        }
        Err(_) => {
            c.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    let child = c.spawn().map_err(|e| format!("Could not start the Android emulator: {}", e))?;
    *CHILD.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    Ok(())
}

// Runs once after Android has booted: on-screen Back/Home/Recents buttons and snappier animations.
fn post_boot() {
    adb(&["shell", "cmd", "overlay", "enable", "com.android.internal.systemui.navbar.threebutton"]);
    for k in ["window_animation_scale", "transition_animation_scale", "animator_duration_scale"] {
        adb(&["shell", "settings", "put", "global", k, "0.5"]);
    }
}

fn reap_child() {
    let mut g = CHILD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = g.as_mut() {
        if !matches!(c.try_wait(), Ok(None)) {
            *g = None;
        }
    }
}

// Starts Android (or resumes it) and waits until it has booted. quiet = keep the window hidden.
fn ensure_vm(quiet: bool) -> Result<(), String> {
    if vm_alive() {
        if PAUSED.load(Ordering::SeqCst) {
            adb_emu(&["avd", "start"]);
            PAUSED.store(false, Ordering::SeqCst);
        }
        LIVE.store(true, Ordering::SeqCst);
        return Ok(());
    }
    reap_child();
    let cfg = load_cfg();
    PAUSED.store(false, Ordering::SeqCst);
    SHOWN.store(!quiet, Ordering::SeqCst);
    if let Err(e) = spawn_emulator(&cfg) {
        SHOWN.store(false, Ordering::SeqCst);
        return Err(e);
    }
    LIVE.store(true, Ordering::SeqCst);
    let t = Instant::now();
    let mut hidden = !quiet;
    loop {
        if quiet && !hidden {
            let h = win::find_window(VM_NAME);
            if h != 0 {
                win::show(h, 0);
                hidden = true;
            }
        }
        if !vm_alive() {
            SHOWN.store(false, Ordering::SeqCst);
            LIVE.store(false, Ordering::SeqCst);
            reap_child();
            return Err("The Android emulator stopped while starting. See emulator.log in the apkdroid folder.".into());
        }
        if adb(&["shell", "getprop", "sys.boot_completed"]).trim() == "1" {
            post_boot();
            return Ok(());
        }
        if t.elapsed() > Duration::from_secs(300) {
            SHOWN.store(false, Ordering::SeqCst);
            return Err("Android did not finish starting in 5 minutes. See emulator.log.".into());
        }
        thread::sleep(Duration::from_millis(1000));
    }
}

// ---------------------------------------------------------------- operations (call with OP held)

fn show_inner() -> Result<(), String> {
    ensure_vm(false)?;
    let h = win::find_window(VM_NAME);
    if h != 0 {
        win::set_vm_window(h);
        win::show(h, 5); // SW_SHOW
        win::show(h, 9); // SW_RESTORE
        win::foreground(h);
    }
    PAUSED.store(false, Ordering::SeqCst);
    SHOWN.store(true, Ordering::SeqCst);
    Ok(())
}

fn pause_inner() {
    let h = win::find_window(VM_NAME);
    if h != 0 {
        win::show(h, 0); // SW_HIDE
    }
    SHOWN.store(false, Ordering::SeqCst);
    if vm_alive() && !PAUSED.load(Ordering::SeqCst) {
        let out = adb_emu(&["avd", "stop"]);
        if out.contains("OK") {
            PAUSED.store(true, Ordering::SeqCst);
            *PAUSED_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        } else {
            log(&format!("could not pause Android: {}", out.trim()));
        }
    }
}

fn shutdown_inner() {
    LIVE.store(false, Ordering::SeqCst);
    SHOWN.store(false, Ordering::SeqCst);
    if vm_alive() {
        if PAUSED.load(Ordering::SeqCst) {
            adb_emu(&["avd", "start"]);
        }
        let saved = adb_emu(&["avd", "snapshot", "save", "default_boot"]);
        if !saved.contains("OK") {
            log(&format!("could not save snapshot: {}", saved.trim()));
        }
        adb_emu(&["kill"]);
        let t = Instant::now();
        while vm_alive() && t.elapsed() < Duration::from_secs(30) {
            thread::sleep(Duration::from_millis(300));
        }
        let mut g = CHILD.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = g.as_mut() {
            if matches!(c.try_wait(), Ok(None)) {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
        *g = None;
    }
    PAUSED.store(false, Ordering::SeqCst);
    let mut c = Command::new(adb_exe());
    c.arg("kill-server");
    run_out(&mut c);
}

fn app_inner(pkg: &str) -> Result<(), String> {
    show_inner()?;
    adb(&["shell", "monkey", "-p", pkg, "-c", "android.intent.category.LAUNCHER", "1"]);
    Ok(())
}

fn install_inner(apk: &str) -> Result<(), String> {
    if !PathBuf::from(apk).exists() {
        return Err(format!("File not found: {}", apk));
    }
    let was_shown = SHOWN.load(Ordering::SeqCst) && vm_alive();
    ensure_vm(!was_shown)?;

    let mut c = Command::new(base().join("tools").join("aapt2.exe"));
    c.args(["dump", "badging", apk]);
    let badging = run_out(&mut c);
    let pkg = badging
        .lines()
        .find(|l| l.starts_with("package:"))
        .and_then(|l| l.split("name='").nth(1))
        .and_then(|s| s.split('\'').next())
        .ok_or("This does not look like a valid APK file")?
        .to_string();
    let label = badging
        .lines()
        .find(|l| l.starts_with("application-label:"))
        .and_then(|l| l.split('\'').nth(1))
        .unwrap_or(&pkg)
        .to_string();

    let r = adb(&["install", "-r", apk]);
    if !r.contains("Success") {
        if !was_shown {
            pause_inner();
        }
        return Err(format!("Install failed: {}", r.trim()));
    }
    let icon = extract_icon(apk, &badging, &pkg);
    make_shortcut(&label, &pkg, icon.as_ref());
    win::balloon("apkdroid", &format!("{} installed. Find it in the Start menu > Android Apps.", label));
    if !was_shown {
        pause_inner();
    }
    Ok(())
}

// ---------------------------------------------------------------- icons and shortcuts

// Pulls the app's PNG icon out of the APK and wraps it as a Windows .ico.
fn extract_icon(apk: &str, badging: &str, pkg: &str) -> Option<PathBuf> {
    let mut best: Option<(u32, String)> = None;
    for l in badging.lines() {
        if let Some(rest) = l.strip_prefix("application-icon-") {
            if let Some((d, p)) = rest.split_once(":'") {
                let p = p.trim_end_matches('\'');
                if p.ends_with(".png") {
                    let dens: u32 = d.parse().unwrap_or(0);
                    if best.as_ref().map_or(true, |b| dens > b.0) {
                        best = Some((dens, p.to_string()));
                    }
                }
            }
        }
    }
    let entry = best?.1;
    let dir = base().join("icons");
    fs::create_dir_all(&dir).ok()?;
    let png_path = dir.join(format!("{}.png", pkg));
    let ps = format!(
        "Add-Type -AssemblyName System.IO.Compression.FileSystem;$z=[IO.Compression.ZipFile]::OpenRead('{}');$e=$z.GetEntry('{}');if($e){{[IO.Compression.ZipFileExtensions]::ExtractToFile($e,'{}',$true)}};$z.Dispose()",
        ps_quote(apk),
        ps_quote(&entry),
        ps_quote(&png_path.to_string_lossy())
    );
    run_out(Command::new("powershell").args(["-NoProfile", "-Command", &ps]));
    let png = fs::read(&png_path).ok()?;
    let _ = fs::remove_file(&png_path);
    if png.len() < 24 || &png[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    let mut ico = Vec::new();
    ico.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
    ico.push(if w >= 256 { 0 } else { w as u8 });
    ico.push(if h >= 256 { 0 } else { h as u8 });
    ico.extend_from_slice(&[0, 0, 1, 0, 32, 0]);
    ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(&png);
    let out = dir.join(format!("{}.ico", pkg));
    fs::write(&out, ico).ok()?;
    Some(out)
}

fn make_shortcut(label: &str, pkg: &str, icon: Option<&PathBuf>) {
    let appdata = match env::var("APPDATA") {
        Ok(v) => v,
        Err(_) => return,
    };
    let dir = PathBuf::from(appdata).join("Microsoft\\Windows\\Start Menu\\Programs\\Android Apps");
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let safe: String = label.chars().filter(|c| !"<>:\"/\\|?*'".contains(*c)).collect();
    let lnk = dir.join(format!("{}.lnk", safe));
    let exe = env::current_exe().unwrap();
    let icon_part = icon
        .map(|i| format!("$s.IconLocation='{}';", ps_quote(&i.to_string_lossy())))
        .unwrap_or_default();
    let ps = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.Arguments='app {}';{}$s.Save()",
        ps_quote(&lnk.to_string_lossy()),
        ps_quote(&exe.to_string_lossy()),
        ps_quote(pkg),
        icon_part
    );
    run_out(Command::new("powershell").args(["-NoProfile", "-Command", &ps]));
}

// ---------------------------------------------------------------- public commands

fn with_op<F: FnOnce() -> Result<(), String>>(f: F) {
    let _g = OP.lock().unwrap_or_else(|e| e.into_inner());
    if let Err(e) = f() {
        log(&e);
        win::balloon("apkdroid", &e);
    }
}

fn cmd_show() {
    with_op(show_inner);
}
fn cmd_pause() {
    with_op(|| {
        pause_inner();
        Ok(())
    });
}
fn cmd_toggle() {
    if SHOWN.load(Ordering::SeqCst) {
        cmd_pause();
    } else {
        cmd_show();
    }
}
fn cmd_shutdown() {
    with_op(|| {
        shutdown_inner();
        Ok(())
    });
}
fn cmd_exit() {
    {
        let _g = OP.lock().unwrap_or_else(|e| e.into_inner());
        shutdown_inner();
    }
    win::remove_tray();
    std::process::exit(0);
}
fn open_in_notepad(file: &str) {
    let _ = Command::new("notepad").arg(base().join(file)).spawn();
}

fn dispatch(cmd: &str, arg: &str) {
    let arg = arg.to_string();
    match cmd {
        "show" => cmd_show(),
        "toggle" => cmd_toggle(),
        "pause" => cmd_pause(),
        "shutdown" => cmd_shutdown(),
        "app" => with_op(move || app_inner(&arg)),
        "install" => with_op(move || install_inner(&arg)),
        "exit" => cmd_exit(),
        _ => {}
    }
}

// Sends an Android key: 4 = Back, 3 = Home, 187 = Recent apps.
fn android_key(code: u32) {
    thread::spawn(move || {
        adb(&["shell", "input", "keyevent", &code.to_string()]);
    });
}

fn on_tray_event(id: u32) {
    thread::spawn(move || match id {
        1 => cmd_toggle(),
        10 => cmd_show(),
        11 => cmd_pause(),
        20 => android_key(4),
        21 => android_key(3),
        22 => android_key(187),
        12 => cmd_shutdown(),
        13 => open_in_notepad("apkdroid.log"),
        14 => cmd_exit(),
        16 => open_in_notepad("config.txt"),
        17 => open_in_notepad("emulator.log"),
        _ => {}
    });
}

// ---------------------------------------------------------------- background threads

fn poll_loop() {
    let auto_min = load_cfg().auto_shutdown_min;
    let mut tick: u32 = 0;
    loop {
        thread::sleep(Duration::from_millis(300));
        tick = tick.wrapping_add(1);
        let _g = match OP.try_lock() {
            Ok(g) => g,
            Err(_) => continue, // an operation is running
        };
        // Minimized = switched back to Windows = pause Android.
        if SHOWN.load(Ordering::SeqCst) && !PAUSED.load(Ordering::SeqCst) {
            let h = win::find_window(VM_NAME);
            if h != 0 {
                win::set_vm_window(h);
            }
            if h != 0 && win::is_iconic(h) {
                pause_inner();
                continue;
            }
        }
        if tick % 10 != 0 {
            continue;
        }
        let alive = vm_alive();
        if LIVE.load(Ordering::SeqCst) && !alive {
            LIVE.store(false, Ordering::SeqCst);
            SHOWN.store(false, Ordering::SeqCst);
            PAUSED.store(false, Ordering::SeqCst);
            reap_child();
            log("Android stopped on its own");
            win::balloon("apkdroid", "Android stopped. Click the tray icon to start it again.");
            continue;
        }
        if alive && PAUSED.load(Ordering::SeqCst) && auto_min > 0 {
            let since = *PAUSED_AT.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(t) = since {
                if t.elapsed() > Duration::from_secs(auto_min * 60) {
                    log("auto shutdown after idle");
                    shutdown_inner();
                }
            }
        }
    }
}

fn handle_conn(s: TcpStream) {
    let mut line = String::new();
    if BufReader::new(&s).read_line(&mut line).is_ok() {
        let line = line.trim_end_matches(['\r', '\n']);
        let (cmd, arg) = line.split_once('\t').unwrap_or((line, ""));
        dispatch(cmd, arg);
    }
}

fn send(cmd: &str, arg: &str) -> bool {
    let addr: SocketAddr = CTRL_ADDR.parse().unwrap();
    match TcpStream::connect_timeout(&addr, Duration::from_secs(1)) {
        Ok(mut s) => s.write_all(format!("{}\t{}\n", cmd, arg).as_bytes()).is_ok(),
        Err(_) => false,
    }
}

fn run_tray(listener: TcpListener, cmd: String, arg: String) {
    // If an earlier run crashed and left the emulator running, put it away so we start clean.
    thread::spawn(|| {
        let _g = OP.lock().unwrap_or_else(|e| e.into_inner());
        if adb(&["get-state"]).trim() == "device" {
            log("closing an Android emulator left over from an earlier run");
            adb_emu(&["kill"]);
        }
    });
    thread::spawn(move || {
        for s in listener.incoming().flatten() {
            thread::spawn(move || handle_conn(s));
        }
    });
    thread::spawn(poll_loop);
    if !cmd.is_empty() {
        thread::spawn(move || dispatch(&cmd, &arg));
    }
    win::run_tray(on_tray_event, android_key); // blocks until exit
}

fn register() {
    let exe = env::current_exe().unwrap();
    let k = "HKCU\\Software\\Classes\\Applications\\apkdroid.exe";
    let val = format!("\"{}\" install \"%1\"", exe.display());
    run_out(Command::new("reg").args(["add", &format!("{}\\shell\\open\\command", k), "/ve", "/d", &val, "/f"]));
    run_out(Command::new("reg").args(["add", &format!("{}\\SupportedTypes", k), "/v", ".apk", "/d", "", "/f"]));
    run_out(Command::new("reg").args(["add", "HKCU\\Software\\Classes\\.apk\\OpenWithList\\apkdroid.exe", "/f"]));
}

fn main() {
    std::panic::set_hook(Box::new(|info| log(&format!("PANIC: {}", info))));
    let a: Vec<String> = env::args().collect();
    let cmd = a.get(1).map(|s| s.as_str()).unwrap_or("");
    let arg = a.get(2).cloned().unwrap_or_default();
    if cmd == "register" {
        register();
        return;
    }
    let (c, arg) = match cmd {
        "install" => ("install", arg),
        "app" | "launch" => ("app", arg),
        "" => ("", String::new()),
        _ => ("show", String::new()),
    };
    match TcpListener::bind(CTRL_ADDR) {
        Ok(l) => run_tray(l, c.to_string(), arg),
        Err(_) => {
            // The tray is already running: hand the request to it.
            if !send(if c.is_empty() { "show" } else { c }, &arg) {
                log("could not reach the running apkdroid");
            }
        }
    }
}

// ---------------------------------------------------------------- Windows glue (tray icon, windows, keys)

#[cfg(windows)]
mod win {
    use std::{
        ffi::c_void,
        mem::{size_of, zeroed},
        ptr::null,
        sync::{
            atomic::{AtomicIsize, Ordering},
            OnceLock,
        },
    };

    type Hwnd = isize;
    const WM_TRAY: u32 = 0x8001; // WM_APP + 1
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_RBUTTONUP: u32 = 0x0205;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }
    #[repr(C)]
    struct Msg {
        hwnd: Hwnd,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
    }
    #[repr(C)]
    struct WndClassW {
        style: u32,
        wnd_proc: Option<unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize>,
        cls_extra: i32,
        wnd_extra: i32,
        instance: isize,
        icon: isize,
        cursor: isize,
        background: isize,
        menu_name: *const u16,
        class_name: *const u16,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }
    #[repr(C)]
    struct NotifyIconData {
        cb_size: u32,
        hwnd: Hwnd,
        id: u32,
        flags: u32,
        callback: u32,
        icon: isize,
        tip: [u16; 128],
        state: u32,
        state_mask: u32,
        info: [u16; 256],
        timeout: u32,
        info_title: [u16; 64],
        info_flags: u32,
        guid: Guid,
        balloon_icon: isize,
    }
    #[repr(C)]
    struct KbdLl {
        vk_code: u32,
        scan_code: u32,
        flags: u32,
        time: u32,
        extra: usize,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(c: *const WndClassW) -> u16;
        fn CreateWindowExW(
            ex: u32,
            class: *const u16,
            name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: Hwnd,
            menu: isize,
            inst: isize,
            param: *const c_void,
        ) -> Hwnd;
        fn DefWindowProcW(h: Hwnd, m: u32, w: usize, l: isize) -> isize;
        fn GetMessageW(m: *mut Msg, h: Hwnd, min: u32, max: u32) -> i32;
        fn TranslateMessage(m: *const Msg) -> i32;
        fn DispatchMessageW(m: *const Msg) -> isize;
        fn CreatePopupMenu() -> isize;
        fn AppendMenuW(m: isize, flags: u32, id: usize, text: *const u16) -> i32;
        fn TrackPopupMenu(m: isize, flags: u32, x: i32, y: i32, reserved: i32, h: Hwnd, rc: *const c_void) -> i32;
        fn DestroyMenu(m: isize) -> i32;
        fn GetCursorPos(p: *mut Point) -> i32;
        fn SetForegroundWindow(h: Hwnd) -> i32;
        fn LoadIconW(inst: isize, name: *const u16) -> isize;
        fn EnumWindows(cb: Option<unsafe extern "system" fn(Hwnd, isize) -> i32>, l: isize) -> i32;
        fn GetWindowTextW(h: Hwnd, buf: *mut u16, max: i32) -> i32;
        fn ShowWindow(h: Hwnd, cmd: i32) -> i32;
        fn IsIconic(h: Hwnd) -> i32;
        fn GetForegroundWindow() -> Hwnd;
        fn SetWindowsHookExW(
            id: i32,
            proc_: Option<unsafe extern "system" fn(i32, usize, isize) -> isize>,
            inst: isize,
            thread: u32,
        ) -> isize;
        fn CallNextHookEx(h: isize, code: i32, wp: usize, lp: isize) -> isize;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(msg: u32, data: *const NotifyIconData) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> isize;
    }

    static TRAY: AtomicIsize = AtomicIsize::new(0);
    static VM_HWND: AtomicIsize = AtomicIsize::new(0);
    static HANDLER: OnceLock<fn(u32)> = OnceLock::new();
    static KEY_HANDLER: OnceLock<fn(u32)> = OnceLock::new();

    pub fn set_vm_window(h: isize) {
        VM_HWND.store(h, Ordering::SeqCst);
    }

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
    fn fill<const N: usize>(dst: &mut [u16; N], s: &str) {
        for (i, c) in s.encode_utf16().take(N - 1).enumerate() {
            dst[i] = c;
        }
    }
    unsafe fn nid(hwnd: Hwnd) -> NotifyIconData {
        let mut d: NotifyIconData = zeroed();
        d.cb_size = size_of::<NotifyIconData>() as u32;
        d.hwnd = hwnd;
        d.id = 1;
        d
    }
    fn fire(id: u32) {
        if let Some(f) = HANDLER.get() {
            f(id);
        }
    }

    // Esc = Back, F2 = Home, F3 = Recent apps, only while the Android window is in front.
    fn key_to_android(vk: u32) -> u32 {
        match vk {
            0x1B => 4,   // VK_ESCAPE -> KEYCODE_BACK
            0x71 => 3,   // VK_F2     -> KEYCODE_HOME
            0x72 => 187, // VK_F3     -> KEYCODE_APP_SWITCH
            _ => 0,
        }
    }

    unsafe extern "system" fn kbd_proc(code: i32, wp: usize, lp: isize) -> isize {
        if code >= 0 {
            let kb = &*(lp as *const KbdLl);
            let a = key_to_android(kb.vk_code);
            if a != 0 {
                let vm = VM_HWND.load(Ordering::SeqCst);
                if vm != 0 && GetForegroundWindow() == vm {
                    if wp == 0x100 || wp == 0x104 {
                        // WM_KEYDOWN / WM_SYSKEYDOWN
                        if let Some(f) = KEY_HANDLER.get() {
                            f(a);
                        }
                    }
                    return 1; // swallow, so Android doesn't also see the raw key
                }
            }
        }
        CallNextHookEx(0, code, wp, lp)
    }

    unsafe fn popup(h: Hwnd) {
        let m = CreatePopupMenu();
        AppendMenuW(m, 0, 10, w("Open Android").as_ptr());
        AppendMenuW(m, 0, 11, w("Pause Android").as_ptr());
        AppendMenuW(m, 0x800, 0, null());
        AppendMenuW(m, 0, 20, w("Back (Esc)").as_ptr());
        AppendMenuW(m, 0, 21, w("Home (F2)").as_ptr());
        AppendMenuW(m, 0, 22, w("Recent apps (F3)").as_ptr());
        AppendMenuW(m, 0x800, 0, null());
        AppendMenuW(m, 0, 12, w("Shut down Android (save and free memory)").as_ptr());
        AppendMenuW(m, 0x800, 0, null());
        AppendMenuW(m, 0, 16, w("Open settings (RAM, CPU, graphics)").as_ptr());
        AppendMenuW(m, 0, 13, w("Open log").as_ptr());
        AppendMenuW(m, 0, 17, w("Open emulator log").as_ptr());
        AppendMenuW(m, 0, 14, w("Exit").as_ptr());
        let mut p = Point { x: 0, y: 0 };
        GetCursorPos(&mut p);
        SetForegroundWindow(h);
        let id = TrackPopupMenu(m, 0x122, p.x, p.y, 0, h, null()); // RIGHTBUTTON | RETURNCMD | BOTTOMALIGN
        DestroyMenu(m);
        if id > 0 {
            fire(id as u32);
        }
    }

    unsafe extern "system" fn wndproc(h: Hwnd, m: u32, wp: usize, lp: isize) -> isize {
        if m == WM_TRAY {
            let ev = (lp as u32) & 0xFFFF;
            if ev == WM_LBUTTONUP {
                fire(1);
            } else if ev == WM_RBUTTONUP {
                popup(h);
            }
            return 0;
        }
        DefWindowProcW(h, m, wp, lp)
    }

    pub fn run_tray(handler: fn(u32), key_handler: fn(u32)) {
        unsafe {
            let _ = HANDLER.set(handler);
            let _ = KEY_HANDLER.set(key_handler);
            let inst = GetModuleHandleW(null());
            SetWindowsHookExW(13, Some(kbd_proc), inst, 0); // WH_KEYBOARD_LL
            let class = w("ApkdroidTrayWindow");
            let wc = WndClassW {
                style: 0,
                wnd_proc: Some(wndproc),
                cls_extra: 0,
                wnd_extra: 0,
                instance: inst,
                icon: 0,
                cursor: 0,
                background: 0,
                menu_name: null(),
                class_name: class.as_ptr(),
            };
            RegisterClassW(&wc);
            let title = w("apkdroid");
            let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0, 0, 0, inst, null());
            TRAY.store(hwnd, Ordering::SeqCst);
            let mut d = nid(hwnd);
            d.flags = 1 | 2 | 4; // MESSAGE | ICON | TIP
            d.callback = WM_TRAY;
            d.icon = LoadIconW(0, 32512usize as *const u16); // IDI_APPLICATION
            fill(&mut d.tip, "Android (click to show or hide)");
            Shell_NotifyIconW(0, &d); // NIM_ADD
            let mut msg: Msg = zeroed();
            while GetMessageW(&mut msg, 0, 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    pub fn remove_tray() {
        unsafe {
            let h = TRAY.load(Ordering::SeqCst);
            if h != 0 {
                let d = nid(h);
                Shell_NotifyIconW(2, &d); // NIM_DELETE
            }
        }
    }

    pub fn balloon(title: &str, msg: &str) {
        unsafe {
            let h = TRAY.load(Ordering::SeqCst);
            if h == 0 {
                return;
            }
            let mut d = nid(h);
            d.flags = 0x10; // NIF_INFO
            fill(&mut d.info, msg);
            fill(&mut d.info_title, title);
            d.info_flags = 1; // NIIF_INFO
            Shell_NotifyIconW(1, &d); // NIM_MODIFY
        }
    }

    struct Find {
        name: String,
        found: Hwnd,
    }
    unsafe extern "system" fn enum_cb(h: Hwnd, l: isize) -> i32 {
        let f = &mut *(l as *mut Find);
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), 256);
        if n > 0 {
            let t = String::from_utf16_lossy(&buf[..n as usize]);
            // The emulator titles its window "Android Emulator - <avd name>:<port>".
            if t.contains("Android Emulator") && t.contains(&f.name) {
                f.found = h;
                return 0; // stop
            }
        }
        1
    }

    pub fn find_window(name: &str) -> isize {
        let mut f = Find { name: name.to_string(), found: 0 };
        unsafe {
            EnumWindows(Some(enum_cb), &mut f as *mut Find as isize);
        }
        f.found
    }
    pub fn is_iconic(h: isize) -> bool {
        unsafe { IsIconic(h) != 0 }
    }
    pub fn show(h: isize, cmd: i32) {
        unsafe {
            ShowWindow(h, cmd);
        }
    }
    pub fn foreground(h: isize) {
        unsafe {
            SetForegroundWindow(h);
        }
    }
}

// Stand-ins so the program logic can be compile-checked on non-Windows machines.
#[cfg(not(windows))]
mod win {
    pub fn set_vm_window(_h: isize) {}
    pub fn run_tray(_h: fn(u32), _k: fn(u32)) {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
        }
    }
    pub fn remove_tray() {}
    pub fn balloon(_t: &str, _m: &str) {}
    pub fn find_window(_name: &str) -> isize {
        0
    }
    pub fn is_iconic(_h: isize) -> bool {
        false
    }
    pub fn show(_h: isize, _c: i32) {}
    pub fn foreground(_h: isize) {}
}
