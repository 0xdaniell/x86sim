//! x86Sim's own guest parts on a retail device (docs/RETAIL.md "x86Sim's guest parts"): the programs a simulator device
//! runs for the app commands and the agents' tools, from the same sources, built for real iOS (host/<part>/arm64-iphoneos:
//! build/mac-build-arm64-shims.sh with X86SIM_PLATFORM=iphoneos, against sdks/iPhoneOS.sdk, which `x86sim dev setup
//! sdks --firmware` makes from a prepared firmware). At every boot they go into the device's root where they differ:
//! - openurl, the app commands' device side, the job com.x86sim.openurl as on a simulator (with x86Sim's own code,
//!   own.m: there is no CoreSimulatorBridge), registered by `fwprep job` from the host's jobs folder. Its HOME is
//!   [`HOME`]: core reaches its queue and its answers there through the running device's root ([`data`]), where a
//!   simulator device's are in its data folder (crate::simctl::Dev::data), and wakes it through a FIFO beside the
//!   queue (crate::openurl).
//! - libsimshim, only its part that loads x86Sim's libraries where they are wanted (host/simshim/compat/simshim_load.c):
//!   ikernel inserts it into every program (--insert-library), and it loads libsimax into those with UIKit, as on a
//!   simulator. simax's sockets are in [`AX`]. Its network capture part (simshim_net.c) loads libsimnet into a
//!   third-party app whose capture is on, as on a simulator; their folder is [`HOME`]/x86sim-net (crate::net::dir).
//!   In webinspectord it listens at [`RWI`] for Web Inspector's debuggers (simshim_rwi.c; crate::rwi), which the boot
//!   turns on ([`WEB_INSPECTOR`]), as a simulator has it.
use anyhow::Result;
use std::path::{Path, PathBuf};

/// openurl's HOME in the guest, the mobile user's: tmp/x86sim-openurl (the queue), var/log/x86sim-openurl.log (its
/// answers); core's crate::devlife::data, as a simulator device's data/ is its user's home
pub const HOME: &str = "/private/var/mobile";

/// simax's sockets: not in HOME's tmp, which iOS empties early in its boot
pub const AX: &str = "/private/var/x86sim/ax";

/// webinspectord's debugger socket (crate::rwi::socket_path)
pub const RWI: &str = "/private/var/x86sim/rwi.sock";

/// Web Inspector's setting (Settings, Apps, Safari, Advanced, Web Inspector), which webinspectord and WebKit's web
/// processes read: on, as a simulator has it (Apple's simulator WebKit is always inspectable)
const WEB_INSPECTOR: &str = "/private/var/mobile/Library/Preferences/com.apple.webinspectord.plist";

/// (the build, relative to the checkout; where it goes in the guest)
const PARTS: [(&str, &str); 9] = [
    ("host/openurl/arm64-iphoneos/openurl", "/usr/libexec/x86sim/openurl"),
    ("host/simshim/arm64-iphoneos/libsimshim.dylib", "/usr/lib/x86sim/libsimshim.dylib"),
    ("host/simax/arm64-iphoneos/libsimax.dylib", "/usr/lib/x86sim/libsimax.dylib"),
    ("host/simnet/arm64-iphoneos/libsimnet.dylib", "/usr/lib/x86sim/libsimnet.dylib"),
    ("host/simmotion/arm64-iphoneos/libsimmotion.dylib", "/usr/lib/x86sim/libsimmotion.dylib"),
    ("host/simbg/arm64-iphoneos/libsimbg.dylib", "/usr/lib/x86sim/libsimbg.dylib"),
    ("host/simshim/arm64-iphoneos/libsimfeatures.dylib", "/usr/lib/x86sim/libsimfeatures.dylib"),
    ("host/oslog/arm64-iphoneos/log", LOG),
    ("host/bluetoothsim/arm64-iphoneos/bluetoothsim", "/usr/libexec/x86sim/bluetoothsim"),
];

/// The system log's reader (crate::simctl, `x86sim log`)
pub const LOG: &str = "/usr/bin/log";

/// The parts libsimshim loads into third-party apps for a device feature: the feature, its part, and the environment that
/// names the part and what it works with (~: [`HOME`]), as crate::mksimdevice's for a simulator
const APP_PARTS: [(&str, usize, &str, &str, &str); 6] = [
    ("motion", 4, "X86SIM_MOTION_DYLIB", "X86SIM_MOTION_DIR", "~/x86sim-motion"),
    ("bgtask", 5, "X86SIM_BG_DYLIB", "X86SIM_BG_DIR", "~/x86sim-bg"),
    ("haptics", 6, "X86SIM_FEATURES_DYLIB", "X86SIM_HAPTICS_LOG", "~/x86sim-haptics.jsonl"),
    ("nfc", 6, "X86SIM_FEATURES_DYLIB", "X86SIM_NFC_DIR", "~/x86sim-nfc"),
    ("arkit", 6, "X86SIM_FEATURES_DYLIB", "X86SIM_ARKIT", "1"),
    ("bluetooth", 6, "X86SIM_FEATURES_DYLIB", "X86SIM_BT_SERVICE", BLUETOOTH),
];

/// The virtual Bluetooth radio's label and Mach service (host/bluetoothsim): iOS's own bluetoothd keeps its own
const BLUETOOTH: &str = "com.x86sim.bluetoothsim";
const OPENURL: &str = "com.x86sim.openurl";

/// launchd's job `label`, in the folder `fwprep job` registers the host's jobs from (iDroid's tools/fwprep/pkgjobs.go)
fn job(root: &Path, label: &str) -> PathBuf {
    at(root, &format!("/private/var/idroid/LaunchDaemons/{label}.plist"))
}

/// Writes that job, where it differs: `program` as the mobile user, whom apps and their settings belong to, as a
/// simulator's processes are all the user's; `more` on top of that
fn put_job(root: &Path, label: &str, program: &str, env: &[(&str, &str)], more: &[(&str, plist::Value)]) -> Result<()> {
    let mut j = plist::Dictionary::new();
    j.insert("Label".into(), label.into());
    j.insert("ProgramArguments".into(), plist::Value::Array(vec![program.into()]));
    j.insert("EnvironmentVariables".into(), plist::Value::Dictionary(env.iter().map(|(k, v)| (k.to_string(), plist::Value::from(*v))).collect()));
    j.insert("UserName".into(), "mobile".into());
    for (k, v) in more {
        j.insert(k.to_string(), v.clone());
    }
    let job = job(root, label);
    std::fs::create_dir_all(job.parent().unwrap_or(root))?;
    let mut b = vec![];
    plist::to_writer_xml(&mut b, &plist::Value::Dictionary(j))?;
    if std::fs::read(&job).ok() != Some(b.clone()) {
        std::fs::write(&job, b)?;
    }
    Ok(())
}

fn at(root: &Path, guest: &str) -> PathBuf {
    root.join(guest.trim_start_matches('/'))
}

/// The parts this system takes: an iPhone's or iPad's (the others' are not built yet)
fn takes(driver: super::Driver) -> bool {
    driver == super::Driver::Phone
}

/// The retail device `dir` gets x86Sim's guest parts (crate::caps): its firmware's system takes them
pub fn serves(dir: &Path) -> bool {
    super::of_dir(dir).is_some_and(|f| takes(f.driver))
}

/// Ours into the device's root `root` (mounted: the boot's own), before `fwprep job`: the parts that are built, openurl's
/// job and folders; without a build of openurl none of ours stays in the root
pub fn install(root: &Path, dev: &Path, driver: super::Driver) -> Result<()> {
    let built = takes(driver) && crate::aot::repo_root().join(PARTS[0].0).is_file();
    if !built {
        for p in PARTS.map(|p| at(root, p.1)).into_iter().chain([job(root, OPENURL), job(root, BLUETOOTH)]) {
            let _ = std::fs::remove_file(p);
        }
        return Ok(());
    }
    for (src, dst) in PARTS {
        let src = crate::aot::repo_root().join(src);
        if src.is_file() {
            let dst = at(root, dst);
            std::fs::create_dir_all(dst.parent().unwrap_or(root))?;
            super::run::copy_changed(&src, &dst)?;
        }
    }
    // (simax's sockets of the last boot's processes: none of them is there any more)
    let _ = std::fs::remove_dir_all(at(root, AX));
    std::fs::create_dir_all(at(root, AX))?;
    for d in ["tmp", "var/log"] {
        std::fs::create_dir_all(at(root, HOME).join(d))?;
    }
    web_inspector_on(&at(root, WEB_INSPECTOR))?;
    super::devimage::install_job(root)?;
    // x86Sim's own app commands (own.m): Apple's CoreSimulatorBridge is a simulator's
    let always = [("RunAtLoad", true.into()), ("KeepAlive", true.into()), ("ProcessType", "Interactive".into())];
    put_job(root, OPENURL, PARTS[0].1, &[("HOME", HOME), ("X86SIM_BRIDGE", "own")], &always)?;
    // (started by the first app that looks for it)
    if app_env(root, dev).contains_key("X86SIM_BT_SERVICE") {
        let service = plist::Value::Dictionary([(BLUETOOTH.to_string(), plist::Value::from(true))].into_iter().collect());
        put_job(root, BLUETOOTH, PARTS[8].1, &[("HOME", HOME), ("X86SIM_BT_SERVICE", BLUETOOTH)], &[("MachServices", service)])?;
    } else {
        let _ = std::fs::remove_file(job(root, BLUETOOTH));
    }
    Ok(())
}

/// RemoteInspectorEnabled in webinspectord's preferences, the others kept
fn web_inspector_on(prefs: &Path) -> Result<()> {
    let mut d = plist::Value::from_file(prefs).ok().and_then(plist::Value::into_dictionary).unwrap_or_default();
    if d.get("RemoteInspectorEnabled").and_then(plist::Value::as_boolean) == Some(true) {
        return Ok(());
    }
    d.insert("RemoteInspectorEnabled".into(), true.into());
    std::fs::create_dir_all(prefs.parent().unwrap_or(prefs))?;
    plist::Value::Dictionary(d).to_file_binary(prefs)?;
    Ok(())
}

/// ikernel's options for ours: the loader into every program, where to find simax and put its sockets, where to find
/// simnet and its folder, webinspectord's socket, the parts of the device's features
pub fn ikernel_args(root: &Path, dev: &Path, driver: super::Driver) -> Vec<String> {
    let (loader, ax, net) = (PARTS[1].1, PARTS[2].1, PARTS[3].1);
    if !takes(driver) || !at(root, loader).is_file() {
        return vec![];
    }
    let mut a = vec!["--insert-library".into(), loader.into(), "--system-env".into(), format!("X86SIM_RWI_SOCKET={RWI}")];
    if at(root, ax).is_file() {
        a.extend(["--system-env".into(), format!("X86SIM_AX_DYLIB={ax}"), "--system-env".into(), format!("X86SIM_AX_DIR={AX}")]);
    }
    if at(root, net).is_file() {
        a.extend(["--system-env".into(), format!("X86SIM_NET_DYLIB={net}"), "--system-env".into(), format!("X86SIM_NET_DIR={HOME}/x86sim-net")]);
    }
    a.extend(app_env(root, dev).into_iter().flat_map(|(k, v)| ["--system-env".into(), format!("{k}={v}")]));
    a
}

/// The environment of the parts whose device feature is on
fn app_env(root: &Path, dev: &Path) -> std::collections::BTreeMap<&'static str, String> {
    let on = crate::features::load(dev);
    let mut env = std::collections::BTreeMap::new();
    let (features, face) = (PARTS[6].1, "X86SIM_FEATURES_DYLIB"); // (its Face ID has no switch, as a simulator's)
    if at(root, features).is_file() {
        env.insert(face, features.to_string());
    }
    let here = APP_PARTS.iter().filter(|p| on.enabled(p.0) && at(root, PARTS[p.1].1).is_file());
    env.extend(here.flat_map(|(_, part, lib, var, value)| [(*lib, PARTS[*part].1.to_string()), (*var, value.replace('~', HOME))]));
    env
}

/// Notes them in the device's sim.env, as a simulator's boot does: what the commands ask whether this boot has a part
pub fn note_app_env(root: &Path, dev: &Path) -> Result<()> {
    let p = dev.join("sim.env");
    let was = std::fs::read_to_string(&p).unwrap_or_default();
    let ours = |l: &str| APP_PARTS.iter().any(|a| l.split('=').next().is_some_and(|k| k == a.2 || k == a.3));
    let mut now: String = was.lines().filter(|l| !ours(l)).map(|l| format!("{l}\n")).collect();
    now.extend(app_env(root, dev).into_iter().map(|(k, v)| format!("{k}={v}\n")));
    if now != was {
        std::fs::write(p, now)?;
    }
    // (a tap's folder: the commands and the apps both write there)
    if let Some(d) = app_env(root, dev).get("X86SIM_NFC_DIR") {
        std::fs::create_dir_all(at(root, d))?;
    }
    Ok(())
}

/// A path in the device's root as the host reaches it: through the running device's root, or in its overlay's upper
/// folder while it is off (what is written there is in the device at its next boot)
pub fn at_root(dir: &Path, guest: &str) -> PathBuf {
    match super::install::root_view(&crate::instance::load(dir)) {
        Some(root) => at(&root, guest),
        None => at(&dir.join("volume/upper"), guest),
    }
}

/// A path here as the retail device it is in has it: None when it is in none's root
pub fn in_guest(p: &Path) -> Option<String> {
    let root = p.ancestors().find(|a| a.ends_with("root") && a.with_file_name(super::MARKER).is_file())?;
    Some(format!("/{}", p.strip_prefix(root).ok()?.display()))
}

/// openurl's HOME as the host reaches it (crate::devlife::data)
pub fn data(dir: &Path) -> PathBuf {
    at_root(dir, HOME)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A path is the guest's only below a retail device's root: not beside it, not in another folder named root
    #[test]
    fn paths_of_a_device_as_it_has_them() {
        let t = crate::dev::testutil::tmp("in-guest");
        let dev = t.join("root/device");
        std::fs::create_dir_all(dev.join("root/private/var")).unwrap();
        std::fs::write(dev.join(crate::retail::MARKER), "{}").unwrap();
        assert_eq!(in_guest(&dev.join("root/private/var/x")).as_deref(), Some("/private/var/x"));
        assert_eq!(in_guest(&dev.join("volume/upper/x")), None);
        assert_eq!(in_guest(&t.join("root/x")), None);
        std::fs::remove_dir_all(t).unwrap();
    }
}
