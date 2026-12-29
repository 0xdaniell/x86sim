//! What the dev tools' tests share: their fixtures, a fresh temp dir, a folder's files
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// tests/dev/fixtures/NAME
pub fn fixtures(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/dev/fixtures").join(name)
}

/// A fresh temp dir (unique: tests run in parallel)
pub fn tmp(name: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("x86sim-test-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Writes a program (a script) that a test starts. Another process writes it: a descriptor of ours open for writing is
/// copied into any child another test starts at that moment, and until that child's exec the program can't be started
/// ("Text file busy")
pub fn program(path: &Path, text: &str) {
    use std::io::Write;
    let mut c = std::process::Command::new("/bin/sh").args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"]).arg(path).stdin(std::process::Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    assert!(c.wait().unwrap().success(), "writing {}", path.display());
}

/// Every file under `root` (its path relative to `root`) and its bytes
pub fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                stack.push(e.path());
            } else {
                out.insert(e.path().strip_prefix(root).unwrap().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap());
            }
        }
    }
    out
}
