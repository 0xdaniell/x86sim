//! The virtual camera of a retail iPhone or iPad (`x86sim camera`, the device feature "camera", off by default): iOS's own
//! cameracaptured, with iDroid's capture provider (external/idroid guest/camera, built by x86Sim:
//! host/idroid/arm64-iphoneos/ISP.mediacapture) in place of the camera hardware's. `fwprep camera` puts it into the root
//! with a capture profile of the lenses there are. Its frames come over iDroid's camera link, a socket beside the root,
//! from the frame server a simulator's camera has too (crate::services::simcam).
use anyhow::{ensure, Result};
use std::path::Path;
use std::process::{Command, Stdio};

/// The size of a lens's frames, stills too (4:3, as an iPhone's sensor; ffmpeg fits the source into it)
pub const SIZE: (u32, u32) = (1920, 1440);

const PROVIDER: &str = "host/idroid/arm64-iphoneos/ISP.mediacapture";

/// What `fwprep camera` writes and a device without a camera must not have
const FILES: [&str; 5] = [
    "System/Library/MediaCapture/ISP.mediacapture",
    "System/Library/PrivateFrameworks/CMCapture.framework/D27/AVCaptureSession.plist",
    "System/Library/PrivateFrameworks/CMCapture.framework/D27/AVCaptureSession.plist.idroid-original",
    "System/Library/PrivateFrameworks/CMCapture.framework/J310/AVCaptureSession.plist",
    "System/Library/PrivateFrameworks/CMCapture.framework/J310/AVCaptureSession.plist.idroid-original",
];

pub fn wanted(dev: &Path) -> bool {
    crate::features::load(dev).enabled("camera") && crate::aot::repo_root().join(PROVIDER).is_file()
}

/// Before the root is mounted: a camera switched off leaves the device's layer
pub fn remove(upper: &Path) {
    // (the camera's services too: the firmware's own registry shows again, `fwprep registry` brings it up to date)
    let registry = ["registry.bin", "registry.version"].map(|f| format!("System/Library/Caches/idroid/{f}"));
    if upper.join(FILES[0]).exists() {
        registry.iter().for_each(|f| drop(std::fs::remove_file(upper.join(f))));
    }
    for f in FILES {
        let _ = std::fs::remove_file(upper.join(f));
    }
}

/// Into the mounted root, before `fwprep registry` publishes the camera's services; `link`: the frame server's socket
pub fn install(root: &Path, link: &Path, state: &Path) -> Result<()> {
    // (an iPhone 14's lenses: the focal length in mm, and the sensor's pixel, in um at its 4032 across, at this width. iOS
    // opens no lens without a pixel size. There is nothing to focus)
    let lens = |focal: f64, aperture: f64, pixel: f64| {
        let pixel = pixel * 4032.0 / f64::from(SIZE.0);
        serde_json::json!({"Width": SIZE.0, "Height": SIZE.1, "FocalLength": focal, "LensFNumber": aperture, "PixelSize": pixel, "HasAutoFocus": false})
    };
    let lenses = state.join("camera-capabilities.json");
    std::fs::write(&lenses, serde_json::json!({"Back Camera": lens(5.7, 1.5, 1.9), "Front Camera": lens(2.69, 1.9, 1.0)}).to_string())?;
    let st = Command::new(super::bin("fwprep")).arg("camera").arg(root).arg(crate::aot::repo_root().join(PROVIDER)).arg(&lenses).stdout(Stdio::null()).status()?;
    ensure!(st.success(), "fwprep camera: {st}");
    // (ikernel looks for it beside the root)
    let at = root.with_file_name("camera.sock");
    let _ = std::fs::remove_file(&at);
    Ok(std::os::unix::fs::symlink(link, at)?)
}
