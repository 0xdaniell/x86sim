//! React Native and Expo apps: the iOS project from `expo prebuild` (or the app's own ios/), its pods from `pod install`
//! (`x86sim dev setup cocoapods`), the build by the CocoaPods workspace builder (`x86sim tool xcbuild`). Metro for their
//! Debug builds: the JavaScript is served from this computer (loopback only, which the phones reach as their own
//! localhost); started by `x86sim dev run`, reloaded by `x86sim dev reload`.
use super::js::{node_module, node_modules, Js};
use super::{titled, tool, Say};
use crate::boot::proc::{same_path, ProcId};
use crate::dev::project::{entries, xcode_path_hash};
use crate::dev::{stream, work_dir, Kind};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// The app's React Native: (major, minor)
fn rn_version(d: &Path) -> Option<(u32, u32)> {
    let f = node_module(d, "react-native/package.json")?;
    let j: serde_json::Value = serde_json::from_slice(&std::fs::read(f).ok()?).ok()?;
    let mut v = j["version"].as_str()?.split('.').map(|n| n.parse().ok());
    Some((v.next()??, v.next()??))
}

/// The ios/ workspace pod install made: (ios dir, workspace)
fn workspace(d: &Path) -> Option<(PathBuf, PathBuf)> {
    let ios = d.join("ios");
    let ws = entries(&ios).into_iter().find(|p| p.extension().is_some_and(|e| e == "xcworkspace"))?;
    Some((ios, ws))
}


/// node_modules, ios/ (expo prebuild), pods: what the build needs, done when missing or out of date
fn prepare(d: &Path, kind: Kind, say: Say) -> Result<Js> {
    let js = node_modules(d, say)?;
    let ios = d.join("ios");
    if kind == Kind::Expo && !ios.is_dir() {
        let mut c = js.cmd("npx");
        c.args(["expo", "prebuild", "--platform", "ios", "--no-install"]).env("CI", "1").current_dir(d);
        titled(c, "expo prebuild --platform ios", say)?;
    }
    anyhow::ensure!(ios.join("Podfile").exists(), "{}: no ios/Podfile (a React Native app has one; Expo makes one with expo prebuild)", d.display());
    let podlock = std::fs::read(ios.join("Podfile.lock")).ok();
    let manifest = std::fs::read(ios.join("Pods/Manifest.lock")).ok();
    if podlock.is_none() || podlock != manifest || crate::fsx::mtime(&ios.join("Podfile")) > crate::fsx::mtime(&ios.join("Pods/Manifest.lock")) || workspace(d).is_none() {
        let mut c = js.cmd(crate::dev::setup::pods::pod().context("CocoaPods is not installed: x86sim dev setup cocoapods")?);
        c.arg("install").current_dir(&ios);
        // React Native 0.82 dropped the old architecture: use_react_native! sets RCT_NEW_ARCH_ENABLED=1, but pods
        // the Podfile reads before it (use_expo_modules!, use_native_modules!) check it already
        if std::env::var_os("RCT_NEW_ARCH_ENABLED").is_none() && rn_version(d).is_some_and(|v| v >= (0, 82)) {
            c.env("RCT_NEW_ARCH_ENABLED", "1");
        }
        titled(c, "pod install", say)?;
    }
    Ok(js)
}

/// A simulator (or DEVICE: sdk iphoneos) build of a React Native / Expo app: the .app
pub fn build(d: &Path, kind: Kind, device: bool, release: bool, say: Say) -> Result<PathBuf> {
    let parallel = kind == Kind::Expo && super::expo_cache::slots() > 1;
    let js = {
        // Package managers, Corepack shims and CocoaPods can mutate shared host state.
        let _prepare = if parallel { Some(super::expo_cache::prepare_lock()?) } else { None };
        prepare(d, kind, say)?
    };
    let compile = |say: Say| {
        let _slot = if parallel { Some(super::expo_cache::producer_slot()?) } else { None };
        compile(d, &js, device, release, say)
    };
    let app = if kind == Kind::Expo && !device && !release && super::expo_cache::budget() > 0 {
        super::expo_cache::build(d, &js, say, compile)?
    } else {
        compile(say)?
    };
    if !device {
        super::expo_cache::note(d, &app);
    }
    Ok(app)
}

fn compile(d: &Path, js: &Js, device: bool, release: bool, say: Say) -> Result<PathBuf> {
    let (ios, ws) = workspace(d).context("no .xcworkspace in ios/ after pod install")?;
    let scheme = ws.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let sdk = if device { "iphoneos" } else { "iphonesimulator" };
    let cfg = if release { "Release" } else { "Debug" };
    let mut c = tool("xcbuild");
    js.apply(&mut c);
    c.arg("-workspace").arg(&ws).args(["-scheme", &scheme, "-sdk", sdk, "-configuration", cfg]).current_dir(&ios);
    if std::env::var_os("XCBUILD_JOBS").is_none() {
        c.args(["-jobs", "4"]);
    }
    say(&format!("== build {scheme} ({sdk}, {cfg})"));
    let mut app = None;
    let rc = stream(c, &mut |l: &str| {
        if let Some(a) = l.strip_prefix("app: ") {
            app = Some(PathBuf::from(a.trim()));
        }
        // ld64.lld says this for every image; it is not news
        if !l.contains("does not support linking for platform") {
            say(l);
        }
    })?;
    anyhow::ensure!(rc == 0, "the build failed (exit {rc})");
    app.context("the build named no .app")
}

/// Expo uses encodeURI for the project root (including spaces and non-ASCII bytes).
fn project_root(value: &str) -> Option<PathBuf> {
    let mut bytes = value.bytes();
    let mut path = Vec::new();
    while let Some(b) = bytes.next() {
        path.push(if b == b'%' {
            let mut digit = || (bytes.next()? as char).to_digit(16);
            (digit()? * 16 + digit()?) as u8
        } else {
            b
        });
    }
    String::from_utf8(path).ok().map(PathBuf::from).filter(|p| p.is_absolute())
}

pub(crate) const DEFAULT_PORT: u16 = 8081;

#[derive(Debug, PartialEq, Eq)]
enum Metro {
    Down,
    Ready,
    Other,
}

/// A running packager with another project needs a separate port. A missing root is never a match for a project.
fn metro_status(response: &str, dir: Option<&Path>) -> Result<Metro> {
    let Some((headers, body)) = response.split_once("\r\n\r\n") else { return Ok(Metro::Down) };
    if !matches!(headers.split_whitespace().nth(1), Some("200")) || body.trim() != "packager-status:running" {
        return Ok(Metro::Down);
    }
    if let Some(dir) = dir {
        let root = headers.lines().filter_map(|h| h.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case("X-React-Native-Project-Root"))
            .and_then(|(_, v)| project_root(v.trim())).context("Metro did not identify its project. Check its /status middleware.")?;
        if !same_path(&root, dir) {
            return Ok(Metro::Other);
        }
    }
    Ok(Metro::Ready)
}

fn metro(port: u16, dir: Option<&Path>) -> Result<Metro> {
    use std::io::{Read, Write};
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), std::time::Duration::from_secs(1)) else { return Ok(Metro::Down) };
    s.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
    s.write_all(b"GET /status HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut b = String::new();
    // Expo flushes the headers while the bundler is still warming up.
    if s.take(65536).read_to_string(&mut b).is_err() {
        return Ok(Metro::Down);
    }
    metro_status(&b, dir)
}

fn metro_files(dir: &Path) -> (PathBuf, PathBuf) {
    let name = xcode_path_hash(&crate::devlife::realpath(dir).to_string_lossy());
    (work_dir().join(format!("metro-{name}.log")), work_dir().join(format!("metro-{name}.pid")))
}

/// An older pid file has just the process identity and always means 8081.
fn started(pidf: &Path) -> Option<(ProcId, u16)> {
    let text = std::fs::read_to_string(pidf).ok()?;
    let mut fields = text.split_whitespace();
    let id = fields.next()?.parse::<ProcId>().ok()?;
    let port = fields.next().map(str::parse).transpose().ok()?.unwrap_or(DEFAULT_PORT);
    (fields.next().is_none() && port != 0 && id.pid > 1 && id.alive()).then_some((id, port))
}

fn stop(id: ProcId) -> bool {
    id.pid > 1 && id.alive() && unsafe { libc::kill(-(id.pid as i32), libc::SIGTERM) == 0 }
}

/// Start once per checkout and keep that port even if the checkout on 8081 goes away.
pub fn start_metro(dir: &Path, kind: &str, say: &mut dyn FnMut(&str)) -> Result<u16> {
    use crate::aot::Lock;
    let (log, pidf) = metro_files(dir);
    let _checkout = Lock::acquire(&pidf.with_extension("lock"), "this project's Metro")?;
    if let Some((_, port)) = started(&pidf) {
        anyhow::ensure!(metro(port, Some(dir))? == Metro::Ready, "check Metro on port {port} (log {}) or stop it with x86sim dev metro DIR --stop", log.display());
        return Ok(port);
    }
    // Two checkouts can ask before either Metro has bound 8081. Only one tries the default.
    let first = Lock::try_acquire(&work_dir().join("metro-8081.lock"))?;
    let port = match metro(DEFAULT_PORT, Some(dir))? {
        Metro::Ready => return Ok(DEFAULT_PORT),
        Metro::Down if first.is_some() => DEFAULT_PORT,
        _ => std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port(),
    };
    let mut c = Js::of(dir)?.cmd("setsid");
    c.arg("npx");
    // Keep the source on loopback. Expo needs CI unset for Fast Refresh.
    if kind == "expo" {
        c.args(["expo", "start", "--port", &port.to_string(), "--host", "localhost"]);
    } else {
        c.args(["react-native", "start", "--port", &port.to_string(), "--host", "127.0.0.1"]);
    }
    c.current_dir(dir).env("BROWSER", "none").env("EXPO_NO_TELEMETRY", "1").env_remove("CI");
    let f = std::fs::File::create(&log)?;
    c.stdin(std::process::Stdio::null()).stdout(f.try_clone()?).stderr(f);
    let mut child = c.spawn().map_err(|e| anyhow::anyhow!("starting Metro: {e}"))?;
    let id = ProcId::of(child.id()).context("Metro exited at startup")?;
    std::thread::spawn(move || child.wait());
    say(&format!("== Metro on localhost:{port} (log {})", log.display()));
    let ready = || -> Result<u16> {
        std::fs::write(&pidf, if port == DEFAULT_PORT { id.to_string() } else { format!("{id} {port}") })?;
        for _ in 0..90 {
            crate::cancel::check()?;
            anyhow::ensure!(id.alive(), "Metro exited at startup (log {})", log.display());
            match metro(port, Some(dir))? {
                Metro::Ready => return Ok(port),
                Metro::Other => anyhow::bail!("another project took port {port}, retry"),
                Metro::Down => crate::cancel::sleep(std::time::Duration::from_secs(1))?,
            }
        }
        anyhow::bail!("Metro did not answer on localhost:{port} within 90 s (log: {})", log.display())
    };
    ready().inspect_err(|_| {
        stop(id);
        let _ = std::fs::remove_file(&pidf);
    })
}

/// Keeps PORT in the app's own settings, where React Native looks at every launch: a launch argument is gone when the app
/// is opened again from the home screen, and the app would then take port 8081, another checkout's JavaScript. On the
/// default port an address saved here before is removed (any other, e.g. one set in the dev menu, stays).
pub fn save_port(inst: &crate::instance::Instance, bundle: &str, port: u16) -> Result<()> {
    let dev = crate::simctl::Dev::new(&inst.dir);
    let defaults = |args: &[&str]| -> Result<(bool, String)> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let mut out = vec![];
        let st = crate::simctl::spawn(&dev, "defaults", &args, &Default::default(), 30.0, &mut |b| out.extend_from_slice(b), &mut |_| {})?;
        Ok((crate::simctl::spawn_exit(st) == 0, String::from_utf8_lossy(&out).trim().to_string()))
    };
    if port != DEFAULT_PORT {
        anyhow::ensure!(defaults(&["write", bundle, JS_LOCATION, &location(port)])?.0, "defaults write failed");
    } else if defaults(&["read", bundle, JS_LOCATION]).is_ok_and(|(ok, v)| ok && saved_here(&v)) {
        anyhow::ensure!(defaults(&["delete", bundle, JS_LOCATION])?.0, "defaults delete failed");
    }
    Ok(())
}

pub(crate) const JS_LOCATION: &str = "RCT_jsLocation";

pub(crate) fn location(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

fn saved_here(value: &str) -> bool {
    value.strip_prefix("127.0.0.1:").is_some_and(|p| p.parse::<u16>().is_ok())
}

/// Stops the Metro this module started for DIR (its process group, by the recorded pid)
pub fn stop_metro(dir: &Path) -> Result<bool> {
    let (_, pidf) = metro_files(dir);
    let _checkout = crate::aot::Lock::acquire(&pidf.with_extension("lock"), "this project's Metro")?;
    let stopped = started(&pidf).is_some_and(|(id, _)| stop(id));
    let _ = std::fs::remove_file(pidf);
    Ok(stopped)
}

/// The project's Metro, or the usual developer-started server on 8081.
pub fn reload(dir: Option<&Path>) -> Result<()> {
    use std::io::{BufRead, BufReader, Read, Write};
    // Old clients omit the project. Never let a reload meant for a second checkout hit the first.
    if dir.is_none() {
        let other = entries(&work_dir()).iter().any(|f| {
            f.file_name().and_then(|s| s.to_str()).is_some_and(|s| s.starts_with("metro-") && s.ends_with(".pid"))
                && started(f).is_some_and(|(_, port)| port != DEFAULT_PORT)
        });
        anyhow::ensure!(!other, "a project uses another Metro port. Pass the project directory (x86sim dev reload DIR or dev_reload with project)");
    }
    let port = dir.and_then(|d| started(&metro_files(d).1)).map_or(DEFAULT_PORT, |(_, port)| port);
    anyhow::ensure!(metro(port, dir)? == Metro::Ready, "no matching Metro on localhost:{port} (x86sim dev run starts it)");
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
    s.write_all(b"POST /reload HTTP/1.0\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
    let mut b = String::new();
    BufReader::new(s.take(4096)).read_line(&mut b)?;
    anyhow::ensure!(b.split_whitespace().nth(1) == Some("200"), "Metro refused the reload: {}", b.trim());
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn metro_belongs_to_one_checkout() {
        let t = crate::dev::tempdir(&crate::aot::scratch(), "metro").unwrap();
        let a = t.0.join("one + 二/mobile");
        let b = t.0.join("two/mobile");
        let link = t.0.join("link");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::os::unix::fs::symlink(&a, &link).unwrap();
        let status = |header: &str| format!("HTTP/1.1 200 OK\r\n{header}\r\n\r\npackager-status:running");
        let reply = status(&format!("x-react-native-project-root: {}/one%20+%20%E4%BA%8C/mobile", t.0.display()));
        assert_eq!(super::metro_status(&reply, Some(&link)).unwrap(), super::Metro::Ready);
        assert_eq!(super::metro_status(&reply, Some(&b)).unwrap(), super::Metro::Other);
        assert!(super::metro_status(&status("Server: Metro"), Some(&a)).is_err());
        assert_eq!(super::metro_status(&status("Server: Metro"), None).unwrap(), super::Metro::Ready);
        assert_eq!(super::metro_status(reply.trim_end_matches("running"), Some(&a)).unwrap(), super::Metro::Down);
        assert_eq!(super::metro_files(&a), super::metro_files(&link));
        assert_ne!(super::metro_files(&a), super::metro_files(&b));
    }

    #[test]
    fn metro_port_follows_a_live_process() {
        let t = crate::dev::tempdir(&crate::aot::scratch(), "metro-pid").unwrap();
        let f = t.0.join("metro.pid");
        let id = super::ProcId::of(std::process::id()).unwrap();
        std::fs::write(&f, id.to_string()).unwrap();
        assert_eq!(super::started(&f), Some((id, 8081)));
        std::fs::write(&f, format!("{id} 18082")).unwrap();
        assert_eq!(super::started(&f), Some((id, 18082)));
        for invalid in [format!("{}:{} 18082", id.pid, id.start + 1), format!("{id} 0"), format!("{id} wrong")] {
            std::fs::write(&f, invalid).unwrap();
            assert_eq!(super::started(&f), None);
        }
    }

    #[test]
    fn only_an_address_saved_here_is_removed() {
        assert!(super::saved_here(&super::location(18082)));
        for other in ["192.168.1.5:8081", "localhost:18082", "127.0.0.1", "127.0.0.1:18082/x", ""] {
            assert!(!super::saved_here(other), "{other}");
        }
    }

    /// The app's React Native: its workspace root's, or its own when it has one
    #[test]
    fn rn_version() {
        let t = crate::aot::scratch().join(format!("rnver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let (root, app) = (t.join("repo"), t.join("repo/packages/app"));
        std::fs::create_dir_all(&app).unwrap();
        assert_eq!(super::rn_version(&app), None);
        std::fs::create_dir_all(root.join("node_modules/react-native")).unwrap();
        std::fs::write(root.join("node_modules/react-native/package.json"), r#"{"version": "0.88.2"}"#).unwrap();
        assert_eq!(super::rn_version(&app), Some((0, 88)));
        std::fs::create_dir_all(app.join("node_modules/react-native")).unwrap();
        std::fs::write(app.join("node_modules/react-native/package.json"), r#"{"version": "0.83.9"}"#).unwrap();
        assert_eq!(super::rn_version(&app), Some((0, 83)));
        std::fs::remove_dir_all(&t).unwrap();
    }
}
