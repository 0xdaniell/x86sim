//! Opt-in, local reuse of the native half of an Expo Debug app. Only the cache's
//! copy is evictable. Each caller leaves with a product in its own build directory.
use super::{js, Say};
use crate::aot::Lock;
use crate::dev::{self, work_dir, TempDir};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn slots() -> usize {
    crate::config::get("X86SIM_EXPO_BUILD_SLOTS").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 32)
}

pub fn budget() -> u64 {
    crate::config::get("X86SIM_EXPO_CACHE_MB").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0).saturating_mul(1024 * 1024)
}

fn wait(paths: &[PathBuf]) -> Result<Lock> {
    loop {
        crate::cancel::check()?;
        for p in paths {
            if let Some(lock) = Lock::try_acquire(p)? {
                return Ok(lock);
            }
        }
        crate::cancel::sleep(std::time::Duration::from_millis(100))?;
    }
}

pub fn workspace_lock(dir: &Path) -> Result<Lock> {
    let root = js::workspace_root(&dir.canonicalize()?).to_owned();
    let id = dev::project::xcode_path_hash(&root.to_string_lossy());
    wait(&[work_dir().join(format!("workspace-{id}.lock"))])
}

pub fn prepare_lock() -> Result<Lock> {
    wait(&[work_dir().join("expo-prepare.lock")])
}

pub fn producer_slot() -> Result<Lock> {
    let paths: Vec<_> = (0..slots()).map(|s| work_dir().join(format!("expo-{s}.lock"))).collect();
    wait(&paths)
}

fn add(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

// Expo can omit the native tree when ios/ is ignored. Include native edits independently,
// including the pod lock and Xcode settings, even in a generated project. ninja's log lies there and
// changes with every build; a project file counts without its object ids, which prebuild makes up.
fn native(hash: &mut Sha256, path: &Path, top: bool) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut files = fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
    files.sort_by_key(|e| e.file_name());
    for entry in files {
        crate::cancel::check()?;
        let name = entry.file_name();
        if top && (name == "Pods" || name == "build" || name == ".ninja_log" || name == ".ninja_deps") {
            continue;
        }
        let ty = entry.file_type()?;
        ensure!(ty.is_dir() || ty.is_file(), "external native input");
        add(hash, name.as_encoded_bytes());
        hash.update(entry.metadata()?.permissions().mode().to_le_bytes());
        if ty.is_dir() {
            hash.update([1]);
            native(hash, &entry.path(), false)?;
            hash.update([2]);
        } else {
            hash.update([0]);
            let mut digest = Sha256::new();
            match (name == "project.pbxproj").then(|| dev::pbxproj::read(&entry.path())) {
                Some(Ok(project)) => digest.update(project.without_ids()),
                _ => std::io::copy(&mut fs::File::open(entry.path())?, &mut digest).map(drop)?,
            }
            hash.update(digest.finalize());
        }
    }
    Ok(())
}

/// What differs between two terminals, agents or starts of the AppImage, and is no input of a build
const SESSION: &[&str] = &[
    "PWD", "OLDPWD", "SHLVL", "_", "OWD", "ARGV0", "APPDIR", "COLUMNS", "LINES", "TERM", "TERM_SESSION_ID", "TMUX", "TMUX_PANE", "STY", "WINDOWID",
    "SSH_AUTH_SOCK", "SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY", "XDG_SESSION_ID", "XDG_ACTIVATION_TOKEN", "INVOCATION_ID", "JOURNAL_STREAM",
    "X86SIM_EXPO_REBUILD", "X86SIM_EXPO_CACHE_MB", "X86SIM_EXPO_BUILD_SLOTS", "X86SIM_GROUP", "X86SIM_PRIORITY", "X86SIM_PHONE", "X86SIM_PHONE_GIVEN", "X86SIM_POOL",
];

/// The environment as the key takes it, sorted: without SESSION, and the AppImage's mount folder (another one at every
/// start) by its name. The program itself is in the key apart from this.
fn build_env(env: Vec<(OsString, OsString)>) -> Vec<(OsString, OsString)> {
    let mount = env.iter().find(|(k, _)| k == "APPDIR").and_then(|(_, v)| v.to_str()).filter(|v| v.len() > 1).map(String::from);
    let mut env: Vec<_> = env.into_iter().filter(|(k, _)| !k.to_str().is_some_and(|k| SESSION.contains(&k))).map(|(k, v)| {
        let v = match (&mount, v.to_str()) {
            (Some(m), Some(s)) => s.replace(m.as_str(), "$APPDIR").into(),
            _ => v,
        };
        (k, v)
    }).collect();
    env.sort();
    env
}

fn key(dir: &Path, js: &js::Js) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    let root = dir.canonicalize()?;
    let git = crate::cancel::output(Command::new("git").current_dir(dir)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir", "--show-toplevel"]))?;
    ensure!(git.status.success(), "no git checkout");
    let paths = std::str::from_utf8(&git.stdout)?.lines().collect::<Vec<_>>();
    ensure!(paths.len() == 2, "ambiguous worktree");
    let mut hash = Sha256::new();
    add(&mut hash, b"expo-v1:arm64-apple-ios-simulator:Debug");
    add(&mut hash, paths[0].as_bytes());
    add(&mut hash, root.strip_prefix(paths[1])?.as_os_str().as_encoded_bytes());
    let (install, _) = js::lock(dir).context("no dependency lock")?;
    for file in ["package.json", "package-lock.json", "yarn.lock", "pnpm-lock.yaml", "bun.lock", "bun.lockb"] {
        if install.join(file).try_exists()? {
            add(&mut hash, file.as_bytes());
            add(&mut hash, &fs::read(install.join(file))?);
        }
    }
    add(&mut hash, &fs::read(dir.join("package.json"))?);
    let ios = dir.join("ios");
    ensure!(ios.join("Podfile.lock").is_file(), "no pod lock");
    native(&mut hash, &ios, true)?;
    let sdk = dev::sdk_path(&dev::sdk_bundle(), "iPhoneSimulator");
    add(&mut hash, &fs::read(sdk.join("SDKSettings.plist"))?);
    for path in [sdk, std::env::current_exe()?, dev::which("swift").context("no swift")?,
                 dev::setup::pods::pod().context("no pod tool")?] {
        let path = path.canonicalize()?;
        let m = path.metadata()?;
        add(&mut hash, path.as_os_str().as_encoded_bytes());
        hash.update(m.ino().to_le_bytes());
        hash.update(m.ctime().to_le_bytes());
        hash.update(m.ctime_nsec().to_le_bytes());
    }
    // Plugins can read the environment. Only its digest participates, never log or store values.
    for (k, v) in build_env(std::env::vars_os().collect()) {
        add(&mut hash, k.as_encoded_bytes());
        add(&mut hash, v.as_encoded_bytes());
    }
    let expo = js::node_module(dir, "expo/package.json").context("no expo install")?;
    let cli = js::node_module(expo.parent().unwrap(), "@expo/fingerprint/bin/cli.js").context("no Expo fingerprint CLI")?;
    let out = crate::cancel::output(js.cmd("node").arg(cli).args(["fingerprint:generate", "--platform", "ios"]).current_dir(dir))?;
    ensure!(out.status.success(), "Expo fingerprint failed");
    let fp: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let sources = fp["sources"].as_array().context("no fingerprint sources")?;
    ensure!(!sources.is_empty() && sources.iter().all(|s| s["hash"].is_string() || s["filePath"] == "ios"), "incomplete fingerprint");
    let digest = fp["hash"].as_str().context("missing fingerprint")?;
    ensure!(digest.len() >= 32 && digest.bytes().all(|b| b.is_ascii_hexdigit()), "invalid fingerprint");
    add(&mut hash, digest.as_bytes());
    Ok(format!("{:x}", hash.finalize()))
}

fn size(path: &Path) -> Result<u64> {
    let mut n = 0;
    for e in fs::read_dir(path)? {
        let e = e?;
        n += if e.file_type()?.is_dir() { size(&e.path())? } else { e.metadata()?.len() };
    }
    Ok(n)
}

fn entry_lock(cache: &Path, key: &str) -> PathBuf {
    cache.join(format!("{key}.lock"))
}

fn trim(cache: &Path, limit: u64) -> Result<()> {
    let _gc = wait(&[cache.join("gc.lock")])?;
    let mut entries = Vec::new();
    let mut total = 0;
    for e in fs::read_dir(cache)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_hexdigit()) || !e.file_type()?.is_dir() {
            continue;
        }
        // A producer may be replacing this generation while we scan.
        let Ok(stamp) = e.metadata().and_then(|m| m.modified()) else { continue };
        let Some(bytes) = fs::read_to_string(e.path().join("bytes")).ok().and_then(|s| s.parse::<u64>().ok()) else { continue };
        total += bytes;
        entries.push((stamp, name, bytes));
    }
    entries.sort();
    for (stamp, k, bytes) in entries {
        if total <= limit {
            break;
        }
        // Never wait for a producer or a reader while holding the collection lock.
        if let Some(_guard) = Lock::try_acquire(&entry_lock(cache, &k))? {
            if fs::metadata(cache.join(&k)).and_then(|m| m.modified()).ok() != Some(stamp) {
                continue;
            }
            fs::remove_dir_all(cache.join(&k))?;
            total -= bytes;
        }
    }
    Ok(())
}

fn copy(app: &Path, parent: &Path, dest: &Path, bytes: u64) -> Result<PathBuf> {
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".copy-{}", crate::rwi::uuid()));
    fs::create_dir(&tmp)?;
    let tmp = TempDir(tmp);
    let out = crate::cancel::output(Command::new("cp").args(["-a", "--reflink=auto", "--"]).arg(app).arg(&tmp.0))?;
    ensure!(out.status.success(), "could not copy Expo product");
    if bytes > 0 {
        fs::write(tmp.0.join("bytes"), bytes.to_string())?;
    }
    fs::rename(&tmp.0, dest)?;
    Ok(dest.join(app.file_name().context("missing app name")?))
}

/// The caller's own copy of a stored app: one per stored build, used again by the next hit. Copies no build used for an
/// hour go (an install may still read a recent one).
fn local_copy(entry: &Path, app: &Path, products: &Path, key: &str) -> Result<PathBuf> {
    let stored = fs::metadata(entry.join("bytes")).and_then(|m| m.modified()).ok();
    let stored = stored.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let dst = products.join(format!("{key}-{stored:x}"));
    let mut result = dst.join(app.file_name().context("missing app name")?);
    if !result.join("Info.plist").is_file() {
        let _ = fs::remove_dir_all(&dst);
        result = copy(app, products, &dst, 0)?;
    }
    let now = std::time::SystemTime::now();
    fs::File::open(&dst)?.set_modified(now)?;
    for e in fs::read_dir(products)?.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| now.duration_since(t).is_ok_and(|d| d.as_secs() > 3600));
        if old && e.path() != dst && e.path().is_dir() {
            let _ = fs::remove_dir_all(e.path());
        }
    }
    Ok(result)
}

fn products(d: &Path) -> PathBuf {
    d.join("ios/build/x86sim")
}

/// Notes which app the last simulator build of D gave, when that is a reused one: what `--no-build` installs
pub fn note(d: &Path, app: &Path) {
    let last = products(d).join("last");
    let _ = match app.strip_prefix(products(d)) {
        Ok(rel) => fs::write(last, rel.as_os_str().as_encoded_bytes()),
        Err(_) => fs::remove_file(last),
    };
}

/// The reused app the last simulator build of D gave
pub fn last(d: &Path) -> Option<PathBuf> {
    Some(products(d).join(fs::read_to_string(products(d).join("last")).ok()?)).filter(|a| a.join("Info.plist").is_file())
}

fn cached(cache: &Path, products: &Path, key: &str, limit: u64, rebuild: bool, say: Say,
          compile: impl FnOnce(Say) -> Result<PathBuf>, unchanged: impl Fn() -> bool) -> Result<PathBuf> {
    let lock = entry_lock(cache, key);
    let guard = if let Some(lock) = Lock::try_acquire(&lock)? {
        lock
    } else {
        let guard = wait(&[lock])?;
        if !unchanged() {
            crate::cancel::check()?;
            return compile(say);
        }
        guard
    };
    let entry = cache.join(key);
    if entry.is_dir() && !rebuild {
        let app = fs::read_dir(&entry)?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|s| s == "app") && p.join("Info.plist").is_file());
        if let Some(app) = app {
            let result = local_copy(&entry, &app, products, key)?;
            fs::File::open(&entry)?.set_modified(std::time::SystemTime::now())?;
            say("== reused Expo Debug simulator app");
            drop(guard);
            trim(cache, limit)?;
            return Ok(result);
        }
    }
    let app = compile(say)?;
    crate::cancel::check()?;
    if entry.is_dir() {
        fs::remove_dir_all(&entry)?;
    }
    let mut publish = || -> Result<()> {
        let bytes = size(&app)?;
        ensure!(app.join("Info.plist").is_file(), "no Info.plist");
        ensure!(bytes <= limit, "{} MB, more than X86SIM_EXPO_CACHE_MB", bytes >> 20);
        ensure!(unchanged(), "its inputs changed during the build");
        copy(&app, cache, &entry, bytes)?;
        say("== cached Expo Debug simulator app");
        Ok(())
    };
    if let Err(e) = publish() {
        crate::cancel::check()?;
        say(&format!("== keeping the local build only ({e})"));
    }
    drop(guard);
    trim(cache, limit)?;
    Ok(app)
}

pub fn build(d: &Path, js: &js::Js, say: Say, compile: impl FnOnce(Say) -> Result<PathBuf>) -> Result<PathBuf> {
    let Ok(k) = key(d, js) else {
        crate::cancel::check()?;
        say("== missing or ambiguous native inputs, building locally");
        return compile(say);
    };
    let rebuild = crate::config::get("X86SIM_EXPO_REBUILD").as_deref() == Some("1");
    cached(&work_dir().join("expo-cache"), &products(d), &k, budget(), rebuild, say, compile,
        || key(d, js).is_ok_and(|after| after == k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn fixture() -> TempDir {
        let tmp = TempDir(std::env::temp_dir().join(crate::rwi::uuid()));
        fs::create_dir_all(tmp.0.join("Demo.app")).unwrap();
        fs::write(tmp.0.join("Demo.app/Info.plist"), b"v1").unwrap();
        tmp
    }

    #[test]
    fn single_producer_private_products_and_eviction() -> Result<()> {
        let tmp = fixture();
        let cache = tmp.0.join("cache");
        let k = "b".repeat(64);
        let calls = AtomicUsize::new(0);
        let run = || cached(&cache, &tmp.0, &k, 16, false, &mut |_| {}, |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(50));
            Ok(tmp.0.join("Demo.app"))
        }, || true);
        let (a, b) = std::thread::scope(|s| {
            let first = s.spawn(run);
            let second = s.spawn(run);
            (first.join().unwrap().unwrap(), second.join().unwrap().unwrap())
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_ne!(a, b);
        fs::write(a.join("Info.plist"), "dirty")?;
        assert_eq!(fs::read_to_string(b.join("Info.plist"))?, "v1");
        let held = wait(&[entry_lock(&cache, &k)])?;
        trim(&cache, 0)?;
        assert!(cache.join(&k).exists());
        drop(held);
        trim(&cache, 0)?;
        assert!(!cache.join(&k).exists());
        assert!(b.join("Info.plist").exists());
        Ok(())
    }

    #[test]
    fn do_not_publish_failures_mutating_inputs_or_oversize_products() -> Result<()> {
        let tmp = fixture();
        let cache = tmp.0.join("cache");
        let k = "d".repeat(64);
        let app = tmp.0.join("Demo.app");
        let run = |limit, stable| cached(&cache, &tmp.0, &k, limit, true, &mut |_| {}, |_| Ok(app.clone()), || stable);
        assert!(cached(&cache, &tmp.0, &k, 10, false, &mut |_| {}, |_| anyhow::bail!("cancelled"), || true).is_err());
        assert!(!cache.join(&k).exists());
        run(10, false)?;
        assert!(!cache.join(&k).exists());
        run(1, true)?;
        assert!(!cache.join(&k).exists());
        run(10, true)?;
        fs::write(app.join("Info.plist"), "v2")?;
        run(10, true)?;
        assert_eq!(fs::read_to_string(cache.join(k).join("Demo.app/Info.plist"))?, "v2");
        Ok(())
    }

    #[test]
    fn a_hit_reuses_its_copy_and_is_the_last_build() -> Result<()> {
        let tmp = fixture();
        let (cache, own, k) = (tmp.0.join("cache"), products(&tmp.0), "e".repeat(64));
        let app = tmp.0.join("Demo.app");
        let run = |rebuild| cached(&cache, &own, &k, 64, rebuild, &mut |_| {}, |_| Ok(app.clone()), || true);
        assert_eq!(run(false)?, app);
        note(&tmp.0, &app);
        assert_eq!(last(&tmp.0), None);
        let old = own.join("old");
        fs::create_dir_all(&old)?;
        fs::File::open(&old)?.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7200))?;
        let hit = run(false)?;
        assert!(hit.starts_with(&own) && !old.exists());
        assert_eq!(run(false)?, hit);
        note(&tmp.0, &hit);
        assert_eq!(last(&tmp.0), Some(hit.clone()));
        // built again under the same key: not the old copy
        fs::write(app.join("Info.plist"), "v2")?;
        assert_eq!(run(true)?, app);
        note(&tmp.0, &app);
        assert_eq!(last(&tmp.0), None);
        assert_eq!(fs::read_to_string(run(false)?.join("Info.plist"))?, "v2");
        Ok(())
    }

    #[test]
    fn a_session_or_mount_is_no_input_but_other_settings_are() {
        let env = |mount: &str, tty: &str, flag: &str| {
            build_env([("APPDIR", mount), ("X86SIM_DARLING_STAGE", &format!("{mount}/usr/share")), ("SSH_TTY", tty), ("FLAG", flag)]
                .map(|(k, v)| (k.into(), v.into())).to_vec())
        };
        let one = env("/tmp/.mount_a", "/dev/pts/1", "1");
        assert_eq!(one, env("/tmp/.mount_b", "/dev/pts/2", "1"));
        assert_ne!(one, env("/tmp/.mount_a", "/dev/pts/1", "2"));
        assert_eq!(one.len(), 2);
    }

    #[test]
    fn independent_slots_and_cancelled_waiter() -> Result<()> {
        let tmp = fixture();
        let paths = [tmp.0.join("first"), tmp.0.join("second")];
        let a = wait(&paths)?;
        let _b = wait(&paths)?;
        assert!(Lock::try_acquire(&paths[0])?.is_none() && Lock::try_acquire(&paths[1])?.is_none());
        crate::cancel::set(Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true))));
        let cancelled = wait(&paths);
        crate::cancel::set(None);
        assert!(cancelled.is_err());
        drop(a);
        assert!(Lock::try_acquire(&paths[0])?.is_some());
        Ok(())
    }

    #[test]
    fn native_changes_invalidate_and_build_output_does_not() -> Result<()> {
        let tmp = fixture();
        let digest = || -> Result<_> {
            let mut hash = Sha256::new();
            native(&mut hash, &tmp.0, true)?;
            Ok(hash.finalize())
        };
        let old = digest()?;
        fs::create_dir(tmp.0.join("build"))?;
        fs::write(tmp.0.join("build/output"), "generated")?;
        fs::write(tmp.0.join(".ninja_log"), "# ninja log v7")?;
        assert_eq!(old, digest()?);
        fs::write(tmp.0.join("Delegate.swift"), "new source")?;
        assert_ne!(old, digest()?);
        Ok(())
    }
}
