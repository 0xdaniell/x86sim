//! What an agent does on a phone, shown to whoever watches it in the hub: each touch of an agent tool (CLI, MCP) and
//! the line it answers with, sent to the viewers (`{"t": "act"}`, share/server.rs) and drawn over the picture by the
//! page alone, so screenshots, recordings and the frame ring stay as the phone drew them.
//! The lines go through a file beside the phone's ring, made by the first viewer: with none, nothing is written.
use crate::instance::Instance;
use serde_json::{json, Value};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

fn file(inst: &Instance) -> PathBuf {
    inst.ring.with_extension("acts")
}

fn note(inst: &Instance, v: Value) {
    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(file(inst)) {
        let _ = f.write_all(format!("{v}\n").as_bytes());
    }
}

/// Fingers about to touch: each from and to (the same point: a tap), normalized in the interface's picture turned `rot`
pub(crate) fn touch(inst: &Instance, rot: u32, fingers: &[((f32, f32), (f32, f32))], ms: u64) {
    // the viewers' picture stands as the device does; an app that didn't turn with it is sideways in it
    let shown = inst.orientation().and_then(|o| crate::hid::orientation_rot(&o)).unwrap_or(rot);
    let turn = |p: (f32, f32)| crate::hid::unrotate(p.0, p.1, rot + 360 - shown);
    let f: Vec<_> = fingers.iter().map(|&(a, b)| (turn(a), turn(b))).map(|(a, b)| [a.0, a.1, b.0, b.1]).collect();
    note(inst, json!({"t": "act", "fingers": f, "ms": ms}));
}

/// An action done, by the line its tool answers
pub(crate) fn did(inst: &Instance, did: &str) {
    note(inst, json!({"t": "act", "did": banner(did)}));
}

/// An action refused: a person has the device (crate::takeover)
pub(crate) fn blocked(inst: &Instance, what: &str) {
    note(inst, json!({"t": "act", "did": format!("Blocked: {what}")}));
}

/// The line for a person: its first one, without the element's ref and point, a typed text or a value set (it may be
/// a password) or an address's query
fn banner(did: &str) -> String {
    let l = did.lines().next().unwrap_or("").trim_end_matches(':');
    if l.starts_with("typed ") {
        return "typed text".into();
    }
    let l = match l.split(' ').next() {
        Some("opened") => l.split(['?', '#']).next().unwrap_or(l),
        Some("set") => l.split(" (").next().unwrap_or(l),
        _ => l,
    };
    let l = l.rfind(" at (").map_or(l, |i| &l[..i]);
    l.split(' ').filter(|w| !w.starts_with("@e")).collect::<Vec<_>>().join(" ")
}

/// The acts from now on, for one viewer
pub struct Tail {
    file: std::fs::File,
    pos: u64,
    line: Vec<u8>,
}

impl Tail {
    pub fn new(inst: &Instance) -> std::io::Result<Tail> {
        let file = std::fs::OpenOptions::new().create(true).append(true).read(true).open(file(inst))?;
        // kept small: other viewers start again at its new end
        if file.metadata()?.len() > 1 << 16 {
            file.set_len(0)?;
        }
        Ok(Tail { pos: file.metadata()?.len(), file, line: vec![] })
    }

    /// The whole lines written since the last call
    pub fn next(&mut self) -> Vec<String> {
        self.pos = self.pos.min(self.file.metadata().map_or(0, |m| m.len()));
        let mut b = vec![];
        if self.file.seek(SeekFrom::Start(self.pos)).and_then(|_| self.file.read_to_end(&mut b)).is_err() {
            return vec![];
        }
        self.pos += b.len() as u64;
        String::from_utf8_lossy(&crate::logs::complete_lines(&mut self.line, &b)).lines().map(str::to_string).collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_banner_keeps_secrets_and_refs_out() {
        let b = super::banner;
        assert_eq!(b("tapped @e19 button \"General\" at (201,319)"), "tapped button \"General\"");
        assert_eq!(b("typed \"hunter2 into it\" into @e3 securefield (now \"hunter2\")"), "typed text");
        assert_eq!(b("set @e4 textfield \"PIN\" (text) from \"\" to \"1234\""), "set textfield \"PIN\"");
        assert_eq!(b("filled 2 field(s):\nPassword: \"hunter2\""), "filled 2 field(s)");
        assert_eq!(b("opened https://example.com/in?token=abc"), "opened https://example.com/in");
    }
}
