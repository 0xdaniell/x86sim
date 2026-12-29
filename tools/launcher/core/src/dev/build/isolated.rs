//! Disposable React Native / Expo builds. A filesystem copy includes untracked edits and
//! workspace packages. Git metadata, old Pods and derived iOS output stay behind.
use crate::dev::TempDir;
use anyhow::{ensure, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

fn private_dir(parent: &Path, tag: &str) -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let path = parent.join(format!("{tag}-{}", crate::rwi::uuid()));
    fs::DirBuilder::new().mode(0o700).create(&path)?;
    Ok(path)
}

// Check the copy before running any package tools. An absolute npm link back into
// the original checkout would otherwise let a prebuild hook edit the source.
fn check_links(root: &Path, dir: &Path) -> Result<()> {
    crate::cancel::check()?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let path = entry.path();
        if ty.is_dir() {
            check_links(root, &path)?;
        } else if ty.is_symlink() {
            ensure!(fs::read_link(&path)?.is_relative() && path.canonicalize().is_ok_and(|p| p.starts_with(root)),
                "isolated build requires a relative link within the workspace: {}", path.display());
        }
    }
    Ok(())
}

pub fn build(dir: &Path, work: &Path, compile: impl FnOnce(&Path) -> Result<PathBuf>) -> Result<PathBuf> {
    let dir = dir.canonicalize()?;
    let root = super::js::scope(&dir).last().context("no workspace")?;
    let work = work.canonicalize()?;
    ensure!(!work.starts_with(root), "choose a scratch directory outside the workspace");
    let stage = TempDir(private_dir(&work, "workspace")?);
    let result = crate::cancel::output(std::process::Command::new("rsync")
        .args(["-rltp", "--exclude=.git", "--exclude=ios/Pods/", "--exclude=ios/build/", "--"])
        .arg(root.join(".")).arg(&stage.0)).context("copying the workspace requires rsync")?;
    ensure!(result.status.success(), "rsync: {}", String::from_utf8_lossy(&result.stderr));
    check_links(&stage.0, &stage.0)?;
    let app = compile(&stage.0.join(dir.strip_prefix(root)?))?.canonicalize()?;
    ensure!(app.is_dir() && app.extension().is_some_and(|e| e == "app") && app.starts_with(&stage.0),
        "expected a staged .app, got {}", app.display());
    let product = private_dir(&work, "product")?;
    let path = product.join(app.file_name().unwrap());
    if let Err(e) = fs::rename(app, &path) {
        let _ = fs::remove_dir(product);
        return Err(e.into());
    }
    Ok(path)
}

/// The private directory of a product made here, removed with the guard (once a phone has the app)
pub(crate) fn product(app: &Path) -> Option<TempDir> {
    let dir = app.parent()?;
    dir.file_name()?.to_str()?.starts_with("product-").then(|| TempDir(dir.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn current_tree_and_workspace_links_without_writeback() -> Result<()> {
        let tmp = TempDir(private_dir(&std::env::temp_dir(), "workspace-test")?);
        let root = tmp.0.join("source");
        let app = root.join("apps/mobile");
        fs::create_dir_all(app.join("ios/Pods"))?;
        fs::create_dir_all(root.join("packages/lib"))?;
        fs::create_dir_all(root.join("node_modules"))?;
        fs::write(root.join("package.json"), r#"{"workspaces":["apps/*"]}"#)?;
        fs::write(root.join("packages/lib/live"), "uncommitted")?;
        symlink("../packages/lib", root.join("node_modules/lib"))?;
        fs::write(app.join("ios/Custom.swift"), "native edit")?;
        let out = build(&app, &tmp.0, |copy| {
            assert_eq!(fs::read_to_string(copy.join("../../node_modules/lib/live"))?, "uncommitted");
            assert!(!copy.join("ios/Pods").exists());
            let product = copy.join("ios/build/Demo.app");
            fs::create_dir_all(&product)?;
            fs::rename(copy.join("ios/Custom.swift"), product.join("payload"))?;
            Ok(product)
        })?;
        assert_eq!(fs::read_to_string(out.join("payload"))?, "native edit");
        assert_eq!(fs::read_to_string(app.join("ios/Custom.swift"))?, "native edit");
        assert!(!app.join("ios/build").exists());
        assert!(product(&app.join("ios/build/Demo.app")).is_none());
        drop(product(&out));
        assert!(!out.exists() && !out.parent().unwrap().exists() && app.exists());
        Ok(())
    }

    #[test]
    fn failures_clean_up_and_escaping_links_are_refused() -> Result<()> {
        let tmp = TempDir(private_dir(&std::env::temp_dir(), "workspace-test")?);
        let root = tmp.0.join("expo");
        fs::create_dir(&root)?;
        let mut staged = PathBuf::new();
        let err = build(&root, &tmp.0, |copy| {
            staged = copy.to_owned();
            fs::create_dir(copy.join("ios"))?;
            anyhow::bail!("interrupted")
        }).unwrap_err();
        assert_eq!(err.to_string(), "interrupted");
        assert!(!staged.exists() && !root.join("ios").exists());
        symlink(&root, root.join("link"))?;
        assert!(build(&root, &tmp.0, |_| panic!()).is_err());
        assert!(build(&root, &root, |_| panic!()).is_err());
        Ok(())
    }
}
