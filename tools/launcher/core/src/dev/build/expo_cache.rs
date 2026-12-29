//! Opt-in, local reuse of the native half of an Expo Debug app. Only the cache's
//! copy is evictable. Each caller leaves with a product in its own build directory.
use super::{js, Say};
use crate::aot::Lock;
use crate::dev::{self, work_dir, TempDir};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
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
// including the pod lock and Xcode settings, even in a generated project.
fn native(hash: &mut Sha256, path: &Path, top: bool) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut files = fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
    files.sort_by_key(|e| e.file_name());
    for entry in files {
        crate::cancel::check()?;
        let name = entry.file_name();
        if top && (name == "Pods" || name == "build") {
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
            std::io::copy(&mut fs::File::open(entry.path())?, &mut digest)?;
            hash.update(digest.finalize());
        }
    }
    Ok(())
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
    let mut env = std::env::vars_os().collect::<Vec<_>>();
    env.sort();
    for (k, v) in env {
        if matches!(k.to_str(), Some("PWD" | "OLDPWD" | "SHLVL" | "_" | "X86SIM_EXPO_REBUILD" | "X86SIM_EXPO_CACHE_MB" | "X86SIM_EXPO_BUILD_SLOTS")) {
            continue;
        }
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
            let dst = products.join(crate::rwi::uuid());
            let result = copy(&app, products, &dst, 0)?;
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
        if bytes <= limit && app.join("Info.plist").is_file() && unchanged() {
            copy(&app, cache, &entry, bytes)?;
            say("== cached Expo Debug simulator app");
        }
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
    cached(&work_dir().join("expo-cache"), &d.join("ios/build/x86sim"), &k, budget(), rebuild, say, compile,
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
        assert_eq!(old, digest()?);
        fs::write(tmp.0.join("Delegate.swift"), "new source")?;
        assert_ne!(old, digest()?);
        Ok(())
    }
}
