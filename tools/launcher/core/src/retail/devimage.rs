//! Apple's developer image for real iOS: what Xcode puts on an iPhone at /System/Developer to test and debug apps on it
//! (testmanagerd, XCTest and its frameworks), which no firmware has. It is in Xcode's XcodeSystemResources.pkg, taken
//! with Apple's simulator parts in the same read of the user's own Xcode.xip (crate::applesim), never committed or shipped.
//! It is unpacked once, as the folder of one more read-only layer of every retail iPhone's and iPad's root (retail/run.rs):
//! no device has a copy, and nothing of it is left in one when it goes.
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// In XcodeSystemResources.pkg
pub const MEMBER: &str = "Library/Developer/CoreDevice/CandidateDDIs/iOS_DDI.dmg";
/// Where a device has it
pub const AT: &str = "/System/Developer";
const JOBS: &str = "/private/var/idroid/LaunchDaemons";
const TESTMANAGERD: &str = "com.apple.dt.testmanagerd.plist";

/// Beside Apple's simulator parts
pub fn beside(applesim: &Path) -> PathBuf {
    applesim.with_file_name("devimage-ios")
}

/// The layer, when the image is here
pub fn layer() -> Option<PathBuf> {
    let d = beside(&crate::applesim::dir());
    in_root(&d).then_some(d)
}

/// Whether this root (the layer's, or a device's) has it
pub fn in_root(root: &Path) -> bool {
    root.join(&AT[1..]).join("usr/libexec/testmanagerd").is_file()
}

fn unzip(image: &Path, to: &Path) -> Result<()> {
    let tool = crate::dev::setup::metal::find_tool(&["7zz", "7z"]).context("7z / 7zz not found (install 7-Zip: the developer image is a disk image)")?;
    let o = std::process::Command::new(tool).args(["x", "-y", "-snld", &format!("-o{}", to.display())]).arg(image).output()?;
    anyhow::ensure!(o.status.success(), "7z: {}: {}", image.display(), String::from_utf8_lossy(&o.stderr).trim());
    Ok(())
}

/// Unpacks iOS_DDI.dmg into the layer `out`, replacing what is there at once
pub fn unpack(dmg: &Path, out: &Path) -> Result<()> {
    let tmp = out.with_extension(format!("tmp.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let r = (|| {
        unzip(dmg, &tmp.join("outer"))?;
        // two images of the same files; the one with .cryptex_info is what iOS 17 and later mount
        let info = std::fs::read_dir(tmp.join("outer"))?.flatten().flat_map(|v| std::fs::read_dir(v.path().join("Restore/Firmware")).into_iter().flatten().flatten()).map(|e| e.path());
        let info = info.into_iter().find(|p| p.extension().is_some_and(|e| e == "cryptex_info")).with_context(|| format!("{}: no developer image in it", dmg.display()))?;
        let image = info.parent().and_then(Path::parent).unwrap_or(&tmp).join(info.file_stem().unwrap_or_default());
        let root = tmp.join("root");
        unzip(&image, &root.join(&AT[1..]))?;
        anyhow::ensure!(in_root(&root), "{}: no testmanagerd in it", dmg.display());
        let _ = std::fs::remove_dir_all(out);
        std::fs::rename(&root, out)?;
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    r
}

/// testmanagerd as a job of launchd's in the device's root, before `fwprep job` registers the folder's; taken out where
/// the root has no developer image
pub fn install_job(root: &Path) -> Result<()> {
    let to = root.join(&JOBS[1..]).join(TESTMANAGERD);
    if !in_root(root) {
        let _ = std::fs::remove_file(to);
        return Ok(());
    }
    let mut job: plist::Dictionary = plist::from_file(root.join(&AT[1..]).join("Library/LaunchDaemons").join(TESTMANAGERD))?;
    // (over the network from Xcode's Mac, which a device here has none of)
    job.remove("RemoteServices");
    std::fs::create_dir_all(to.parent().unwrap_or(root))?;
    let mut b = vec![];
    plist::to_writer_xml(&mut b, &job)?;
    if std::fs::read(&to).ok() != Some(b.clone()) {
        std::fs::write(&to, b)?;
    }
    Ok(())
}
