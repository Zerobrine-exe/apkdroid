// apkdroid: double-click an APK -> installed -> appears in Start menu -> opens in its own window.
// Nothing stays running when no app is open. The VM starts on launch and stops after the last app closes.
//
// Layout next to apkdroid.exe (install.ps1 creates all of this):
//   vm\qemu\qemu-system-x86_64.exe   (QEMU for Windows, uses WHPX)
//   vm\android.qcow2                 (Android-x86 9.0 image)
//   tools\adb.exe, tools\aapt2.exe, tools\scrcpy.exe
//
// Commands:
//   apkdroid register            one-time: adds "Open with apkdroid" for .apk files
//   apkdroid firstrun            one-time: shows Android so you can enable USB debugging
//   apkdroid install <file.apk>  start VM if needed, install, create Start menu shortcut
//   apkdroid launch <package>    start VM if needed, open the app in its own window

use std::{
    env, fs,
    io::{Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const ADB_ADDR: &str = "127.0.0.1:5555";
const QMP_ADDR: &str = "127.0.0.1:4444";
const SNAP: &str = "apkdroid";

fn base() -> PathBuf {
    env::current_exe().unwrap().parent().unwrap().to_path_buf()
}
fn tool(name: &str) -> PathBuf {
    base().join("tools").join(name)
}
fn run_out(cmd: &mut Command) -> String {
    let out = cmd.stdin(Stdio::null()).output().expect("failed to run command");
    String::from_utf8_lossy(&out.stdout).to_string()
}
fn adb(args: &[&str]) -> String {
    let mut c = Command::new(tool("adb.exe"));
    c.args(["-s", ADB_ADDR]).args(args);
    no_window(&mut c);
    run_out(&mut c)
}
fn adb_connect() {
    let mut c = Command::new(tool("adb.exe"));
    c.args(["connect", ADB_ADDR]);
    no_window(&mut c);
    run_out(&mut c);
}
fn no_window(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

fn vm_running() -> bool {
    TcpStream::connect_timeout(&QMP_ADDR.parse().unwrap(), Duration::from_millis(300)).is_ok()
}

fn qemu_command(visible: bool, use_snapshot: bool) -> Command {
    let vm = base().join("vm");
    let mut c = Command::new(vm.join("qemu").join("qemu-system-x86_64.exe"));
    c.args(["-accel", "whpx,kernel-irqchip=off", "-machine", "q35", "-cpu", "qemu64"])
        .args(["-m", "2048", "-smp", "2"])
        .arg("-drive")
        .arg(format!("file={},if=virtio,cache=writeback", vm.join("android.qcow2").display()))
        .args(["-netdev", "user,id=n0,hostfwd=tcp:127.0.0.1:5555-:5555"])
        .args(["-device", "virtio-net-pci,netdev=n0", "-vga", "std"])
        .args(["-qmp", &format!("tcp:{},server,nowait", QMP_ADDR)]);
    if visible {
        c.args(["-display", "gtk", "-device", "qemu-xhci", "-device", "usb-tablet"]);
    } else {
        c.args(["-display", "none"]);
        no_window(&mut c);
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    }
    if use_snapshot {
        c.args(["-loadvm", SNAP]);
    }
    c
}

fn start_vm() {
    if vm_running() {
        return;
    }
    let use_snapshot = base().join("vm").join("has_snapshot").exists();
    qemu_command(false, use_snapshot)
        .spawn()
        .expect("could not start QEMU (is virtualization on, and did install.ps1 finish?)");

    // Wait for adb + Android boot (snapshot restore skips most of this).
    let t = Instant::now();
    loop {
        adb_connect();
        if adb(&["shell", "getprop", "sys.boot_completed"]).trim() == "1" {
            break;
        }
        if t.elapsed() > Duration::from_secs(120) {
            // A broken snapshot is the most likely cause: forget it so next time cold-boots.
            let _ = fs::remove_file(base().join("vm").join("has_snapshot"));
            panic!("Android did not boot in 120s (run 'apkdroid firstrun' if USB debugging is not enabled yet)");
        }
        thread::sleep(Duration::from_millis(500));
    }
}

fn qmp(cmd: &str) {
    if let Ok(mut s) = TcpStream::connect(QMP_ADDR) {
        let mut buf = [0u8; 4096];
        let _ = s.read(&mut buf); // greeting
        let _ = s.write_all(b"{\"execute\":\"qmp_capabilities\"}\n");
        let _ = s.read(&mut buf);
        let _ = s.write_all(format!("{}\n", cmd).as_bytes());
        s.set_read_timeout(Some(Duration::from_secs(60))).ok();
        let _ = s.read(&mut buf);
    }
}

fn stop_vm_if_idle() {
    thread::sleep(Duration::from_secs(8)); // grace period if user opens another app
    let tl = run_out(no_window(Command::new("tasklist").args(["/FI", "IMAGENAME eq scrcpy.exe"])));
    if tl.contains("scrcpy.exe") {
        return;
    }
    // Save state so next start is a few seconds, then power off.
    qmp(&format!(
        "{{\"execute\":\"human-monitor-command\",\"arguments\":{{\"command-line\":\"savevm {}\"}}}}",
        SNAP
    ));
    let _ = fs::write(base().join("vm").join("has_snapshot"), "1");
    qmp("{\"execute\":\"quit\"}");
}

fn install(apk: &str) {
    start_vm();
    // Name + package from the APK itself.
    let badging = run_out(no_window(Command::new(tool("aapt2.exe")).args(["dump", "badging", apk])));
    let pkg = badging
        .lines()
        .find(|l| l.starts_with("package:"))
        .and_then(|l| l.split("name='").nth(1))
        .and_then(|s| s.split('\'').next())
        .expect("not a valid APK")
        .to_string();
    let label = badging
        .lines()
        .find(|l| l.starts_with("application-label:"))
        .and_then(|l| l.split('\'').nth(1))
        .unwrap_or(&pkg)
        .to_string();

    let r = adb(&["install", "-r", apk]);
    if !r.contains("Success") {
        panic!("install failed: {}", r);
    }
    make_shortcut(&label, &pkg);
    stop_vm_if_idle();
}

fn make_shortcut(label: &str, pkg: &str) {
    let dir = PathBuf::from(env::var("APPDATA").unwrap())
        .join("Microsoft\\Windows\\Start Menu\\Programs\\Android Apps");
    fs::create_dir_all(&dir).unwrap();
    let safe: String = label.chars().filter(|c| !"<>:\"/\\|?*'".contains(*c)).collect();
    let lnk = dir.join(format!("{}.lnk", safe));
    let exe = env::current_exe().unwrap();
    let ps = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.Arguments='launch {}';$s.WindowStyle=7;$s.Save()",
        lnk.display(), exe.display(), pkg
    );
    run_out(no_window(Command::new("powershell").args(["-NoProfile", "-Command", &ps])));
}

fn launch(pkg: &str) {
    start_vm();
    let mut c = Command::new(tool("scrcpy.exe"));
    c.args(["--serial", ADB_ADDR, "--new-display=1080x1920/240", &format!("--start-app={}", pkg)]);
    no_window(&mut c);
    let mut child = c.spawn().expect("scrcpy missing in tools\\");
    let _ = child.wait();
    stop_vm_if_idle();
}

// One-time setup: show the Android screen, wait for the user to turn on USB debugging and tap
// "Always allow" on the adb prompt, then power Android off cleanly.
fn firstrun() {
    if vm_running() {
        println!("Android is already running. Close it and try again.");
        return;
    }
    let _ = fs::remove_file(base().join("vm").join("has_snapshot"));
    qemu_command(true, false).spawn().expect("could not start QEMU");
    println!("A window with Android is opening (first boot takes a minute or two).");
    println!("In it: Settings > About > tap 'Build number' 7 times, then Settings > System >");
    println!("Developer options > turn on USB debugging. When a prompt asks to allow this");
    println!("computer, tick 'Always allow' and tap OK. This window finishes by itself.");
    let t = Instant::now();
    loop {
        adb_connect();
        let devices = run_out(no_window(Command::new(tool("adb.exe")).arg("devices")));
        if devices.lines().any(|l| l.starts_with(ADB_ADDR) && l.ends_with("device")) {
            break;
        }
        if t.elapsed() > Duration::from_secs(1800) {
            println!("Timed out waiting for USB debugging. Run firstrun again.");
            return;
        }
        thread::sleep(Duration::from_secs(2));
    }
    let _ = adb(&["shell", "reboot", "-p"]);
    thread::sleep(Duration::from_secs(5));
    println!("Done. Now double-click any .apk file.");
}

fn register() {
    let exe = env::current_exe().unwrap();
    let key = "HKCU\\Software\\Classes\\Applications\\apkdroid.exe\\shell\\open\\command";
    let val = format!("\"{}\" install \"%1\"", exe.display());
    run_out(Command::new("reg").args(["add", key, "/ve", "/d", &val, "/f"]));
    run_out(Command::new("reg").args([
        "add", "HKCU\\Software\\Classes\\.apk\\OpenWithList\\apkdroid.exe", "/f",
    ]));
    println!("Done. Right-click an .apk > Open with > apkdroid > Always.");
}

fn main() {
    let a: Vec<String> = env::args().collect();
    match (a.get(1).map(|s| s.as_str()), a.get(2)) {
        (Some("install"), Some(f)) => install(f),
        (Some("launch"), Some(p)) => launch(p),
        (Some("firstrun"), _) => firstrun(),
        (Some("register"), _) => register(),
        _ => println!("usage: apkdroid register | firstrun | install <file.apk> | launch <package>"),
    }
}
