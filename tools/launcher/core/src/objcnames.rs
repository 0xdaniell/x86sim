//! Objective-C method names of an image in a device's shared cache (x86sim profile on a retail device). Its local
//! symbols are in a file a retail device does not keep, but every class still lists its methods: the names Apple's tools
//! print, `-[UIView layoutSubviews]`.
use crate::dyldcache::Cache;
use crate::macho::{u32le, u64le, AddrSpace, Header};

const BASE: u64 = crate::dyldcache::DEVICE_BASE;

fn word(c: &Cache, a: u64) -> Option<u64> {
    c.read(a, 8).map(|b| u64le(b, 0))
}

/// (a prepared firmware's cache has whole addresses: iDroid's fwprep resolves the chained fixups)
fn pointer(c: &Cache, a: u64) -> Option<u64> {
    word(c, a).map(|v| v & 0x7f_ffff_ffff).filter(|&v| v >= BASE)
}

fn string(c: &Cache, a: u64) -> Option<String> {
    // (a string may end just before memory that is not there)
    let b = (0..=8).rev().find_map(|k| c.read(a, 1 << k))?;
    let n = b.iter().position(|&x| x == 0).unwrap_or(b.len());
    std::str::from_utf8(&b[..n]).ok().filter(|s| !s.is_empty()).map(String::from)
}

/// `at` plus the signed 32-bit offset it holds
fn relative(c: &Cache, at: u64) -> Option<u64> {
    c.read(at, 4).map(|b| at.wrapping_add_signed(i64::from(u32le(b, 0) as i32)))
}

/// The methods' (address, selector) of the list at `list`; `selectors`: what the cache's name offsets start from
fn methods(c: &Cache, list: u64, selectors: u64, out: &mut Vec<(u64, String)>) -> Option<()> {
    if list & 1 != 0 {
        // the class's own list and those of its categories: { image index: 16 bits, offset: 48 } each
        let list = list & !1;
        let n = u32le(c.read(list + 4, 4)?, 0).min(4096);
        for i in 0..u64::from(n) {
            let at = list + 8 + 8 * i;
            methods(c, at.wrapping_add_signed(word(c, at)? as i64 >> 16) & !1, selectors, out);
        }
        return Some(());
    }
    let head = c.read(list, 8)?;
    // (relative lists only: a cache has no others)
    if u32le(head, 0) & 0x8000_0000 == 0 {
        return None;
    }
    for i in 0..u64::from(u32le(head, 4).min(0x1_0000)) {
        let at = list + 8 + 12 * i;
        let name = selectors.wrapping_add_signed(i64::from(u32le(c.read(at, 4)?, 0) as i32));
        out.push((relative(c, at + 8)?, string(c, name)?));
    }
    Some(())
}

/// The pointers of the image's sections of that name
fn list<'a>(c: &'a Cache, h: &'a Header, section: &'a str) -> impl Iterator<Item = u64> + 'a {
    h.sections.iter().filter(move |s| s.name == section).flat_map(move |s| (0..s.size / 8).filter_map(move |i| pointer(c, s.addr + 8 * i)))
}

/// class_t's class_ro_t
fn class_ro(c: &Cache, class: u64) -> Option<u64> {
    pointer(c, class + 32).map(|p| p & !7)
}

fn class_name(c: &Cache, class: u64) -> Option<String> {
    string(c, pointer(c, class_ro(c, class)? + 24)?)
}

/// (address in the cache, name) of each method in the image's code: its classes', and its categories' on any class
pub fn of(c: &Cache, h: &Header) -> Vec<(u64, String)> {
    let selectors = || {
        // dyld_cache_header.objcOptsOffset; ObjCOptimizationHeader.relativeMethodSelectorBaseAddressOffset
        let opts = word(c, BASE + 0x1d0)?;
        Some(BASE + word(c, BASE + opts + 48)?)
    };
    let Some(selectors) = selectors() else { return vec![] };
    // (list, "-" or "+", class with its category)
    let mut lists: Vec<(Option<u64>, char, String)> = vec![];
    for class in list(c, h, "__objc_classlist") {
        let Some(name) = class_name(c, class) else { continue };
        let methods = |class: u64| pointer(c, class_ro(c, class)? + 32);
        lists.push((pointer(c, class).and_then(methods), '+', name.clone()));
        lists.push((methods(class), '-', name));
    }
    for category in list(c, h, "__objc_catlist") {
        let name = || Some(format!("{}({})", class_name(c, pointer(c, category + 8)?)?, string(c, pointer(c, category)?)?));
        let Some(name) = name() else { continue };
        lists.push((pointer(c, category + 24), '+', name.clone()));
        lists.push((pointer(c, category + 16), '-', name));
    }
    let code = h.code_ranges();
    let mut out = vec![];
    for (at, sign, name) in lists {
        let mut m = vec![];
        if let Some(at) = at {
            methods(c, at, selectors, &mut m);
        }
        // (a class's list has the categories of other images too)
        m.retain(|(a, _)| code.iter().any(|r| (r.0..r.1).contains(a)));
        out.extend(m.into_iter().map(|(a, sel)| (a, format!("{sign}[{name} {sel}]"))));
    }
    out
}

#[cfg(test)]
mod tests {
    /// DEVICE_CACHE_DIR: a device's cache folder (none is in the repository: it is Apple's)
    #[test]
    #[ignore]
    fn names_of_a_real_cache() {
        let dir = std::env::var("DEVICE_CACHE_DIR").unwrap();
        let c = super::Cache::open_named(dir.as_ref(), crate::dyldcache::DEVICE_CACHE_NAME).unwrap();
        let ui = c.images.iter().find(|i| i.path.ends_with("/UIKitCore")).unwrap();
        let h = c.header(ui).unwrap();
        let names = super::of(&c, &h);
        for n in ["-[UIView layoutSubviews]", "+[UIApplication sharedApplication]", "-[UIMotionEvent _shakeState]", "-[NSString(UIKitAdditions) _asMenuElementImage]"] {
            assert!(names.iter().any(|(_, x)| x == n), "{n} of {}", names.len());
        }
    }
}
