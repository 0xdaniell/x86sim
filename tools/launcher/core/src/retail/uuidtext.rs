//! The log texts of a retail firmware's shared cache, `/private/var/db/uuidtext/dsc/<cache UUID>`. logd stores a message
//! as the place of its format string, and what reads the log (Apple's `log`, LoggingSupport) finds a system library's
//! strings in this file: without it two thirds of a retail device's log read `<compose failure [shared UUID]>`. On a real
//! device logd makes it out of the installed cache, which it does not do under ikernel; this makes the same one.
//!
//! The file (version 2, as iOS and macOS 27 have it): "hcsd", the counts of ranges and images; the ranges, by address (one
//! per string section); the images, by address; the sections' bytes; the images' paths. Offsets of code are the cache's.
use crate::dyldcache::Cache;
use crate::macho::AddrSpace;
use anyhow::{Context, Result};
use std::io::Write;
use std::path::Path;

struct Image {
    text: u64,
    size: u32,
    uuid: [u8; 16],
    path: String,
    /// (address, bytes) of its string sections
    strings: Vec<(u64, usize)>,
}

fn images(c: &Cache) -> Vec<Image> {
    let mut v: Vec<Image> = c
        .images
        .iter()
        .filter_map(|i| {
            let h = c.header(i)?;
            let text = h.segments.iter().find(|s| s.name == "__TEXT")?;
            let strings = h.sections.iter().filter(|s| s.segname == "__TEXT" && matches!(s.name.as_str(), "__cstring" | "__oslogstring") && s.size > 0);
            Some(Image { text: text.vmaddr, size: text.vmsize as u32, uuid: h.uuid?, path: i.path.clone(), strings: strings.map(|s| (s.addr, s.size as usize)).collect() })
        })
        .collect();
    v.sort_by_key(|i| i.text);
    v
}

fn write(c: &Cache, base: u64, out: &mut impl Write) -> Result<()> {
    let images = images(c);
    let mut ranges: Vec<(u64, usize, usize)> = images.iter().enumerate().flat_map(|(n, i)| i.strings.iter().map(move |&(a, l)| (a, l, n))).collect();
    ranges.sort_unstable();
    let mut at = 16 + 24 * ranges.len() + 32 * images.len();
    out.write_all(b"hcsd\x02\0\0\0")?;
    out.write_all(&(ranges.len() as u32).to_le_bytes())?;
    out.write_all(&(images.len() as u32).to_le_bytes())?;
    for &(a, l, n) in &ranges {
        out.write_all(&(a - base).to_le_bytes())?;
        out.write_all(&u32::try_from(at)?.to_le_bytes())?;
        out.write_all(&(l as u32).to_le_bytes())?;
        out.write_all(&(n as u64).to_le_bytes())?;
        at += l;
    }
    for i in &images {
        out.write_all(&(i.text - base).to_le_bytes())?;
        out.write_all(&i.size.to_le_bytes())?;
        out.write_all(&i.uuid)?;
        out.write_all(&u32::try_from(at)?.to_le_bytes())?;
        at += i.path.len() + 1;
    }
    for &(a, l, _) in &ranges {
        out.write_all(c.read(a, l).context("a section outside the cache")?)?;
    }
    for i in &images {
        out.write_all(i.path.as_bytes())?;
        out.write_all(&[0])?;
    }
    Ok(())
}

/// Puts the file into the firmware (every device's lower layer) once
pub fn ensure(firmware: &Path) -> Result<()> {
    let c = Cache::open(firmware)?;
    let dir = firmware.join("private/var/db/uuidtext/dsc");
    let to = dir.join(c.uuid_hex().to_uppercase());
    if to.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    let part = dir.join(format!(".{}", std::process::id()));
    let made = std::fs::File::create(&part).map_err(Into::into).and_then(|f| {
        let mut w = std::io::BufWriter::with_capacity(1 << 20, f);
        write(&c, crate::dyldcache::DEVICE_BASE, &mut w)?;
        Ok(w.flush()?)
    });
    match made {
        Ok(()) => Ok(std::fs::rename(&part, &to)?),
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}
