//! The services of iOS a retail device goes without: its switched-off features (crate::features, `retail` in
//! features-def.json) as launchd's own list of disabled services, which launchd reads when it starts. fwprep's list
//! (what no retail device can use: tools/fwprep/launchd.go) and what was switched off inside the device stay as they
//! are: what this adds is noted in `<device>/services-off.json`, and only that is taken back.
use crate::features::{self, Profile};
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const LIST: &str = "private/var/db/com.apple.xpc.launchd/disabled.plist";
const NOTE: &str = "services-off.json";

/// The services no switched-on feature needs, of those that are off
fn off(p: &Profile) -> BTreeSet<&'static str> {
    let of = |on: bool| features::defs().of(true).filter(move |f| p.enabled(&f.id) == on).flat_map(|f| f.retail.iter().map(String::as_str));
    let keep: BTreeSet<&str> = of(true).collect();
    of(false).filter(|l| !keep.contains(l)).collect()
}

/// Writes launchd's list in the device's root (mounted); how many services are off by it. After `fwprep job`, which at
/// every boot puts services back on that iDroid's device runs. As fwprep, with mode 0644 whatever the umask: launchd starts
/// an empty list instead of one its group may write to
pub fn apply(root: &Path, device: &Path) -> Result<usize> {
    let (list, note) = (root.join(LIST), device.join(NOTE));
    let off = off(&features::load(device));
    let ours: BTreeSet<String> = std::fs::read(&note).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if off.is_empty() && ours.is_empty() {
        return Ok(0);
    }
    let was: plist::Dictionary = if list.exists() { plist::from_file(&list).with_context(|| list.display().to_string())? } else { Default::default() };
    let mut now = was.clone();
    now.retain(|k, _| !ours.contains(k));
    let add: BTreeSet<&str> = off.iter().copied().filter(|l| now.get(l).and_then(|v| v.as_boolean()) != Some(true)).collect();
    for l in &add {
        now.insert(l.to_string(), true.into());
    }
    // both old and new until the list is written: a service is never left off by a boot that ended here
    crate::aot::write_json(&note, &ours.iter().map(String::as_str).chain(add.iter().copied()).collect::<BTreeSet<_>>())?;
    if now != was {
        std::fs::create_dir_all(list.parent().context("no folder")?)?;
        let new = list.with_extension("plist.new");
        plist::to_file_xml(&new, &now)?;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o644))?;
        std::fs::rename(&new, &list)?;
    }
    crate::aot::write_json(&note, &add)?;
    Ok(off.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Switched off, launchd's list has a feature's services, except those a feature that is on also needs; switched
    /// on again it is what it was, with what others put into it
    #[test]
    fn the_list_takes_back_only_what_it_added() {
        let dev = crate::dev::testutil::tmp("retail-services");
        std::fs::write(dev.join(crate::retail::MARKER), r#"{"firmware": "iPhone14-7_27.3.1_24C101"}"#).unwrap();
        let list = dev.join(LIST);
        std::fs::create_dir_all(list.parent().unwrap()).unwrap();
        let read = || plist::from_file::<_, plist::Dictionary>(&list).unwrap();
        let disabled = |l: &str| read().get(l).and_then(|v| v.as_boolean());
        let mut first = plist::Dictionary::new();
        // fwprep's; one of homekit's that is off already; one a user switched on by hand
        for (l, off) in [("com.apple.CommCenter", true), ("com.apple.homed", true), ("com.apple.homeeventsd", false)] {
            first.insert(l.into(), off.into());
        }
        plist::to_file_xml(&list, &first).unwrap();
        assert_eq!(apply(&dev, &dev).unwrap(), 0);
        features::set(&dev, "homekit", false).unwrap();
        features::set(&dev, "widgets", false).unwrap();
        apply(&dev, &dev).unwrap();
        assert_eq!(disabled("com.apple.chronod"), Some(true));
        assert_eq!(disabled("com.apple.homeeventsd"), Some(true));
        assert_eq!(disabled("com.apple.linkd"), None, "Siri needs it too");
        features::set(&dev, "homekit", true).unwrap();
        features::set(&dev, "widgets", true).unwrap();
        apply(&dev, &dev).unwrap();
        assert_eq!(disabled("com.apple.homed"), Some(true));
        assert_eq!(disabled("com.apple.chronod"), None);
        assert_ne!(disabled("com.apple.homeeventsd"), Some(true));
        std::fs::remove_dir_all(dev).unwrap();
    }
}
