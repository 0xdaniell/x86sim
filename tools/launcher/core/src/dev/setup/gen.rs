//! Dependency managers and project generators, built here from source with the Linux Swift toolchain: Carthage (a
//! Cartfile; with tools/dev/carthage/patches for macOS-only APIs), XcodeGen (project.yml), Tuist's ProjectDescription
//! (Project.swift; the project is written by XcodeGen). Each lives in $XDG_DATA_HOME/omarchy-apple-dev/NAME/NAME-<version>
//! with `current` pointing at it. Carthage and XcodeGen link the Swift runtime statically: that dir is shared by every
//! dev home, and a binary that linked the toolchain's runtime stopped running once that toolchain (a temporary
//! X86SIM_DEV_HOME's, a replaced swift-frontend view) was gone. ProjectDescription is a library the manifest's own
//! compile links, so it stays dynamic.
use super::super::status::Piece;
use super::super::{assets, data_dir, pins, stream, tempdir, which};
use crate::dev::sh;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A tool: its setup id, title, the file that says it is installed (in current/), what it is for
struct Tool {
    id: &'static str,
    title: &'static str,
    marker: &'static str,
    needed_for: &'static str,
}

const TOOLS: &[Tool] = &[
    Tool { id: "carthage", title: "Carthage", marker: "carthage", needed_for: "apps with a Cartfile need it; built here from source, about 85 MB" },
    // the default build settings too: without them a project.yml target gets no PRODUCT_NAME (see add_setting_presets)
    Tool { id: "xcodegen", title: "XcodeGen", marker: XCODEGEN_PRESETS_MARKER, needed_for: "apps with a project.yml need it; built here from source, about 95 MB" },
    Tool { id: "tuist", title: "Tuist", marker: "lib/libProjectDescription.so", needed_for: "apps with a Tuist Project.swift need it (and XcodeGen); about 10 MB" },
];

/// XcodeGen's default build settings, next to its binary
const XCODEGEN_PRESETS_MARKER: &str = "SettingPresets/base.yml";

/// The setup steps this module installs
pub fn is_tool(id: &str) -> bool {
    TOOLS.iter().any(|t| t.id == id)
}

/// A setup job's "== " headings, for its progress
pub fn job_steps(id: &str) -> &'static [&'static str] {
    match id {
        "carthage" => &["== carthage: fetch", "== carthage: patch", "== carthage: build"],
        "xcodegen" => &["== xcodegen: fetch", "== xcodegen: build", "== xcodegen: add its default build settings"],
        "tuist" => &["== tuist: fetch", "== tuist: build"],
        _ => &[],
    }
}

/// What is wrong with an Install::Old
const OLD: &str = "an older build, which can fail on a list in a property list";

/// The file in an install dir that says how its program was linked (sdk::STATIC_STDLIB)
const LINKED: &str = "linked";

/// What an install dir (NAME/current, NAME/NAME-<version>) holds
#[derive(Debug, PartialEq)]
enum Install {
    Ready,
    /// a program linked another way than setup links it now, or XcodeGen without its default build settings: setup builds
    /// it again
    Old,
    Missing,
}

fn install_state(t: &Tool, d: &Path) -> Install {
    let whole = d.join(t.marker).exists();
    // Tuist's is a library, linked dynamically
    if whole && (t.id == "tuist" || std::fs::read_to_string(d.join(LINKED)).is_ok_and(|l| l == super::sdk::STATIC_STDLIB.join(" "))) {
        Install::Ready
    } else if whole || d.join(t.id).exists() {
        Install::Old
    } else {
        Install::Missing
    }
}

/// The installed tool's dir (NAME/current), when installed: an old build too, which still does most projects
pub fn current(id: &str) -> Option<PathBuf> {
    let t = TOOLS.iter().find(|t| t.id == id)?;
    let d = data_dir(id).join("current");
    d.join(t.marker).exists().then_some(d)
}

/// The line that says the installed tool is an old build and how to update it; None when it is up to date or missing
pub fn old_note(id: &str) -> Option<String> {
    let t = TOOLS.iter().find(|t| t.id == id)?;
    (install_state(t, &data_dir(id).join("current")) == Install::Old).then(|| format!("{} is {OLD}; update it: x86sim dev setup {id}", t.title))
}

/// Whether the installed tool's program starts (`<id> version`); else the first line it printed. A program whose shared
/// libraries are gone (the Swift runtime of a dev home deleted since it was built) is still on disk, so its marker alone
/// does not say it works. Tuist installs a library, nothing to run.
fn runs(t: &Tool, d: &Path) -> Result<(), String> {
    if t.id == "tuist" {
        return Ok(());
    }
    let o = Command::new(d.join(t.id)).arg("version").stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if o.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&o.stderr);
    Err(err.lines().find(|l| !l.trim().is_empty()).unwrap_or("it exits with an error").trim().to_string())
}

/// What the installed one says it is
fn version(id: &str, d: &Path) -> String {
    let out = |args: &[&str]| crate::dev::stdout(Command::new(d.join(id)).args(args)).unwrap_or_default().trim().to_string();
    match id {
        "carthage" => format!("carthage {}", out(&["version"])),
        "xcodegen" => format!("xcodegen {}", out(&["version"]).trim_start_matches("Version: ")),
        _ => format!("tuist {} (ProjectDescription for Linux, projects written by XcodeGen)", std::fs::read_to_string(d.join("version")).unwrap_or_default().trim()),
    }
}

pub fn pieces() -> Vec<Piece> {
    TOOLS
        .iter()
        .map(|t| {
            let d = data_dir(t.id).join("current");
            match install_state(t, &d) {
                Install::Ready => match runs(t, &d) {
                    Ok(()) => Piece::new(t.id, t.title, "ok", version(t.id, &d), ""),
                    Err(e) => Piece::new(t.id, t.title, "stale", format!("installed, but it does not run: {e}"), format!("x86sim dev setup {}", t.id)),
                },
                Install::Old => Piece::new(t.id, t.title, "stale", OLD, format!("x86sim dev setup {}", t.id)),
                Install::Missing => Piece::new(t.id, t.title, "warn", format!("not installed ({})", t.needed_for), format!("x86sim dev setup {}", t.id)),
            }
        })
        .collect()
}

fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).stdin(Stdio::null());
    c
}

/// `swift build -c release -j 4` in DIR (nice; native build system: sdk::NATIVE), its output to `say`
fn swift_build(dir: &Path, extra: &[&str], say: &mut dyn FnMut(&str)) -> Result<PathBuf> {
    let swift = which("swift").context("needs the Linux Swift toolchain: x86sim dev setup swift")?;
    let mut c = super::super::command("nice");
    c.arg(&swift).args(["build", "-c", "release", "-j", "4"]).args(super::sdk::NATIVE).args(extra).current_dir(dir);
    anyhow::ensure!(stream(c, say)? == 0, "swift build failed in {}", dir.display());
    let o = super::super::command(&swift).args(["build", "-c", "release", "--show-bin-path"]).args(super::sdk::NATIVE).current_dir(dir).output()?;
    Ok(PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()))
}

/// Clones REPO at its release tag and checks the pinned commit
fn clone(id: &str, into: &Path, say: &mut dyn FnMut(&str)) -> Result<()> {
    let p = pins::get(id);
    say(&format!("== {id}: fetch {}", p.version));
    sh(Command::new("git").args(["-c", "advice.detachedHead=false", "clone", "-q", "--depth", "1", "-b", &p.version, &p.repo]).arg(into))?;
    let head = git(into).args(["rev-parse", "HEAD"]).output()?;
    anyhow::ensure!(String::from_utf8_lossy(&head.stdout).trim() == p.commit, "{id}: {} is not commit {}", p.version, p.commit);
    Ok(())
}

/// Copies a file or directory tree
fn copy(from: &Path, to: &Path) -> Result<()> {
    sh(Command::new("cp").arg("-R").arg(from).arg(to))
}

/// XcodeGen reads its default build settings (SettingPresets/*.yml: base, Configs/debug, Platforms/iOS, Products/…)
/// from the first of (SettingsBuilder.swift): the dir a symlinked xcodegen points into, ./SettingPresets in the working
/// dir, next to its binary, ../share/xcodegen, its sources (by #file), and its SwiftPM resource bundle, which it looks up
/// only as XcodeGen_XcodeGenKit.bundle, SwiftPM's name on macOS (on Linux SwiftPM writes XcodeGen_XcodeGenKit.resources,
/// never read). With none of them `xcodegen generate` printed `No "base" settings found`, a target without its own
/// PRODUCT_NAME built as `.app`, and xcodebuild stopped at "Multiple commands produce
/// '…/Debug-iphonesimulator/.app'" (exit 65). The folder from the sources goes next to the binary (the build runs
/// current/xcodegen itself, no symlink).
fn add_setting_presets(src: &Path, to: &Path) -> Result<()> {
    let presets = src.join("SettingPresets");
    anyhow::ensure!(presets.join("base.yml").is_file(), "XcodeGen's sources have no SettingPresets/base.yml in {}", src.display());
    copy(&presets, &to.join("SettingPresets"))
}

/// `x86sim dev setup carthage|xcodegen|tuist`
pub fn install(id: &str, say: &mut dyn FnMut(&str)) -> Result<i32> {
    anyhow::ensure!(is_tool(id), "unknown tool {id}");
    say(&format!("== {id}: install"));
    let p = pins::get(id);
    let root = data_dir(id);
    let name = format!("{id}-{}", p.version);
    let dest = root.join(&name);
    let tool = TOOLS.iter().find(|t| t.id == id).unwrap();
    if install_state(tool, &dest) == Install::Old {
        say(&format!("{id}: the installed one is an older build: building it again"));
    }
    if install_state(tool, &dest) != Install::Ready || runs(tool, &dest).is_err() {
        which("swift").context("needs the Linux Swift toolchain: x86sim dev setup swift")?;
        std::fs::create_dir_all(&root)?;
        let src = tempdir(&root, ".build")?;
        let out = PathBuf::from(format!("{}.tmp", dest.display()));
        let _ = std::fs::remove_dir_all(&out);
        match id {
            "carthage" => {
                let s = src.0.join("Carthage");
                clone(id, &s, say)?;
                sh(super::super::command("swift").args(["package", "resolve"]).current_dir(&s))?;
                say("== carthage: patch for Linux");
                let patches = assets().join("carthage/patches");
                sh(git(&s).arg("apply").arg(patches.join("Carthage.patch")))?;
                sh(Command::new("chmod").args(["-R", "u+w"]).arg(s.join(".build/checkouts")))?;
                for dep in ["ReactiveSwift", "ReactiveTask", "Tentacle"] {
                    sh(git(&s.join(".build/checkouts").join(dep)).arg("apply").arg(patches.join(format!("{dep}.patch"))))?;
                }
                say("== carthage: build");
                let bin = swift_build(&s, &[&super::sdk::STATIC_STDLIB[..], &["--product", "carthage"]].concat(), say)?;
                std::fs::create_dir_all(&out)?;
                std::fs::copy(bin.join("carthage"), out.join("carthage"))?;
            }
            "xcodegen" => {
                let s = src.0.join("XcodeGen");
                clone(id, &s, say)?;
                say("== xcodegen: build");
                let bin = swift_build(&s, &[&super::sdk::STATIC_STDLIB[..], &["--product", "xcodegen"]].concat(), say)?;
                std::fs::create_dir_all(&out)?;
                std::fs::copy(bin.join("xcodegen"), out.join("xcodegen"))?;
                // not its resource bundle: SwiftPM names it .resources here, and XcodeGen looks for .bundle only
                say("== xcodegen: add its default build settings");
                add_setting_presets(&s, &out)?;
            }
            _ => {
                // Tuist runs on macOS only, but the library its manifests are written against is plain Swift: just
                // ProjectDescription, as a shared library
                say(&format!("== tuist: fetch ProjectDescription {}", p.version));
                let t = src.0.join("tuist");
                sh(Command::new("git").args(["init", "-q"]).arg(&t))?;
                sh(git(&t).args(["sparse-checkout", "set", "--no-cone", "/cli/Sources/ProjectDescription"]))?;
                sh(git(&t).args(["fetch", "-q", "--depth", "1", &p.repo, &format!("refs/tags/{}", p.version)]))?;
                let head = git(&t).args(["rev-parse", "FETCH_HEAD^{commit}"]).output()?;
                anyhow::ensure!(String::from_utf8_lossy(&head.stdout).trim() == p.commit, "tuist: {} is not {}", p.version, p.commit);
                sh(git(&t).args(["-c", "advice.detachedHead=false", "checkout", "-q", "FETCH_HEAD"]))?;
                let pd = src.0.join("pd");
                std::fs::create_dir_all(pd.join("Sources"))?;
                copy(&t.join("cli/Sources/ProjectDescription"), &pd.join("Sources"))?;
                let _ = std::fs::remove_dir_all(pd.join("Sources/ProjectDescription/ProjectDescription.docc"));
                let _ = std::fs::remove_file(pd.join("Sources/ProjectDescription/AGENTS.md"));
                std::fs::write(pd.join("Package.swift"), TUIST_PACKAGE)?;
                say("== tuist: build ProjectDescription");
                let bin = swift_build(&pd, &[], say)?;
                std::fs::create_dir_all(out.join("lib"))?;
                std::fs::create_dir_all(out.join("modules"))?;
                std::fs::copy(bin.join("libProjectDescription.so"), out.join("lib/libProjectDescription.so"))?;
                // the module: next to the library (Swift Build) or in Modules/ (SwiftPM's native build)
                let m = bin.join("ProjectDescription.swiftmodule");
                let m = if m.exists() { m } else { bin.join("Modules/ProjectDescription.swiftmodule") };
                copy(&m, &out.join("modules"))?;
                std::fs::write(out.join("version"), format!("{}\n", p.version))?;
            }
        }
        if id != "tuist" {
            std::fs::write(out.join(LINKED), super::sdk::STATIC_STDLIB.join(" "))?;
        }
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::rename(&out, &dest)?;
    }
    let cur = root.join("current");
    let _ = std::fs::remove_file(&cur);
    std::os::unix::fs::symlink(&name, &cur)?;
    say(&format!("{id}: {}", version(id, &cur)));
    Ok(0)
}

const TUIST_PACKAGE: &str = r#"// swift-tools-version: 6.0
import PackageDescription
let package = Package(
    name: "ProjectDescription",
    products: [.library(name: "ProjectDescription", type: .dynamic, targets: ["ProjectDescription"])],
    targets: [.target(name: "ProjectDescription")]
)
"#;

#[cfg(test)]
mod tests {
    use super::*;

    /// An install setup would link another way now (XcodeGen from before Foundation's Array bridging was linked in fails on
    /// a list in an Info.plist), or one without XcodeGen's default build settings, is built again; one like now's is kept
    #[test]
    fn an_older_build_is_built_again() {
        let d = crate::aot::scratch().join(format!("gen-old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let tool = |id| TOOLS.iter().find(|t| t.id == id).unwrap();
        let (src, out) = (d.join("XcodeGen"), d.join("xcodegen-2.49.0"));
        std::fs::create_dir_all(src.join("SettingPresets/Products")).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        assert_eq!(install_state(tool("xcodegen"), &out), Install::Missing);
        std::fs::write(out.join("xcodegen"), "").unwrap();
        std::fs::write(out.join(LINKED), super::super::sdk::STATIC_STDLIB.join(" ")).unwrap();
        // sources without the settings are refused rather than installed without them
        assert!(add_setting_presets(&src, &out).is_err());
        assert_eq!(install_state(tool("xcodegen"), &out), Install::Old);
        std::fs::write(src.join("SettingPresets/base.yml"), "ALWAYS_SEARCH_USER_PATHS: NO\n").unwrap();
        std::fs::write(src.join("SettingPresets/Products/application.yml"), "PRODUCT_NAME: $(TARGET_NAME)\n").unwrap();
        add_setting_presets(&src, &out).unwrap();
        assert_eq!(std::fs::read_to_string(out.join("SettingPresets/Products/application.yml")).unwrap(), "PRODUCT_NAME: $(TARGET_NAME)\n");
        assert_eq!(install_state(tool("xcodegen"), &out), Install::Ready);
        std::fs::write(out.join(LINKED), "--static-swift-stdlib").unwrap();
        assert_eq!(install_state(tool("xcodegen"), &out), Install::Old);
        std::fs::remove_file(out.join(LINKED)).unwrap();
        assert_eq!(install_state(tool("xcodegen"), &out), Install::Old);
        // Tuist's library is not linked this way
        std::fs::create_dir_all(out.join("lib")).unwrap();
        assert_eq!(install_state(tool("tuist"), &out), Install::Missing);
        std::fs::write(out.join("lib/libProjectDescription.so"), "").unwrap();
        assert_eq!(install_state(tool("tuist"), &out), Install::Ready);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An installed program that no longer starts (its Swift runtime gone with the dev home it was built in) is not
    /// working: status says so and setup builds it again, though its marker is there
    #[test]
    fn a_tool_that_does_not_start_is_not_installed() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::aot::scratch().join(format!("gen-runs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let carthage = TOOLS.iter().find(|t| t.id == "carthage").unwrap();
        let tool = |body: &str| {
            std::fs::write(d.join("carthage"), format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(d.join("carthage"), std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        tool("[ \"$1\" = version ] && echo 0.40.0");
        assert_eq!(runs(carthage, &d), Ok(()));
        tool("echo 'carthage: error while loading shared libraries: libswiftCore.so: cannot open shared object file' >&2; exit 127");
        assert_eq!(runs(carthage, &d), Err("carthage: error while loading shared libraries: libswiftCore.so: cannot open shared object file".into()));
        // Tuist's install is a library: nothing to start
        let tuist = TOOLS.iter().find(|t| t.id == "tuist").unwrap();
        assert_eq!(runs(tuist, &d.join("none")), Ok(()));
        let _ = std::fs::remove_dir_all(&d);
    }
}
