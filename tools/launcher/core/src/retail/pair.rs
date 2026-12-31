//! A retail iPhone and Apple Watch paired with each other (`x86sim pair`, crate::pairs): between real devices what a pair
//! says to each other goes through IDS, Apple's messaging, over an encrypted Bluetooth and Wi-Fi link. Here
//! host/simpair, which libsimshim loads into the daemons that talk to the paired device, hands those messages out at a
//! socket per daemon in [`DIR`], and each device's boot ([`super::run`]) joins its daemons with the peer's boot:
//!   daemons <- [`DIR`]/NAME-PID.sock -> this boot <- crate::pairs::sock_dir()/UDID.sock -> the peer's boot
//! The Watch's boot takes the iPhone's connection. A frame is its length (u32, little-endian) and a property list whose
//! "t" says what it is: `svc` (a daemon has IDS service "s"), `hello` (nanoregistryd: this device's pairing versions),
//! `msg` and `ack` (to service "s" of the peer, passed on as they are), `sock` (a stream's bytes, to daemon "s"), `info` (between the boots: what the other device
//! is) and `peer` (that to a daemon, with "up": the peer is on). A message for a service no daemon has yet waits, and
//! wakes its daemon as IDS does, through the service's -idswake Mach service.
use crate::instance::Instance;
use anyhow::Result;
use plist::{Dictionary, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The daemons' sockets in the guest
pub const DIR: &str = "/private/var/x86sim/pair";

/// What nanoregistryd has of paired devices, in the user's Library: its registry, its mark that this one did not come out of
/// a backup, and its alerts ("Pair Apple Watch: an iPhone that has been unpaired from your Apple Watch")
const REGISTRY: [&str; 4] = ["DeviceRegistry", "DeviceRegistry.state", "DeviceRegistry.dontBackUp", "Preferences/com.apple.NanoRegistry.plist"];

/// What is kept for a peer that is off, or a daemon that does not come
const WAITING: usize = 512;

/// A message into a queue, in place of one it says it replaces (`one`, IDS's queue-one identifier)
fn queue(q: &mut Vec<Vec<u8>>, b: Vec<u8>) {
    let one = |b: &[u8]| decode(b).and_then(|(_, s, mut d)| Some((s, d.remove("sub"), d.remove("one")?)));
    if let Some(k) = one(&b) {
        q.retain(|o| one(o).as_ref() != Some(&k));
    }
    if q.len() < WAITING {
        q.push(b);
    }
}

/// The active pair the device boots with: is it the iPhone, and the peer's UDID
pub fn of(inst: &Instance) -> Option<(bool, String)> {
    let pairs = crate::pairs::list();
    let p = crate::pairs::active_pair(&pairs, &inst.udid)?;
    Some((p.phone == inst.udid, p.peer_of(&inst.udid)?.to_string()))
}

/// Before the boot, into the device's root: the daemons' folder; a registry that knows another device than the pair's
/// (unpaired or paired anew since) goes, as `<device>/pair-cleanup` has a simulator do
pub fn prepare(root: &Path, inst: &Instance) -> Result<()> {
    std::fs::write(inst.dir.join("pair-boot"), format!("{}\n", crate::pairs::expected_boot(&crate::pairs::list(), &inst.udid)))?;
    let dir = root.join(DIR.trim_start_matches('/'));
    let _ = std::fs::remove_dir_all(&dir);
    let pair = of(inst);
    let cleanup = inst.dir.join("pair-cleanup");
    if cleanup.exists() || pair.as_ref().is_none_or(|p| known(inst).is_none_or(|k| k.get("uuid").and_then(Value::as_string) != Some(&p.1))) {
        for d in REGISTRY {
            let at = root.join("private/var/mobile/Library").join(d);
            let _ = std::fs::remove_dir_all(&at).or_else(|_| std::fs::remove_file(&at));
        }
        let _ = std::fs::remove_file(note(inst));
        let _ = std::fs::remove_file(cleanup);
    }
    if pair.is_some() {
        std::fs::create_dir_all(&dir)?;
        std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o777))?;
    }
    Ok(())
}

/// What the peer said of itself last (its `info`): a device whose peer is off still knows it
fn note(inst: &Instance) -> PathBuf {
    inst.dir.join("pair-peer.plist")
}

fn known(inst: &Instance) -> Option<Dictionary> {
    plist::from_file(note(inst)).ok()
}

fn read_frame(s: &mut UnixStream) -> std::io::Result<Vec<u8>> {
    let mut n = [0; 4];
    s.read_exact(&mut n)?;
    let n = u32::from_le_bytes(n) as usize;
    if n > 256 << 20 {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut b = vec![0; n];
    s.read_exact(&mut b)?;
    Ok(b)
}

/// Frames to one connection, written by a thread of its own: whoever sends holds the state's lock, and must not wait for
/// the other end (the two boots would wait for each other)
#[derive(Clone)]
struct Out(std::sync::mpsc::Sender<Vec<u8>>);

impl Out {
    fn new(mut s: UnixStream) -> Out {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let sent = rx.iter().all(|b| s.write_all(&(b.len() as u32).to_le_bytes()).and_then(|_| s.write_all(&b)).is_ok());
            if !sent {
                let _ = s.shutdown(std::net::Shutdown::Both); // (its reader ends)
            }
        });
        Out(tx)
    }

    /// false: the connection is gone
    fn send(&self, b: &[u8]) -> bool {
        self.0.send(b.to_vec()).is_ok()
    }
}

fn encode(t: &str, d: &Dictionary, more: &[(&str, Value)]) -> Vec<u8> {
    let mut d = d.clone();
    d.insert("t".into(), t.into());
    d.extend(more.iter().map(|(k, v)| (k.to_string(), v.clone())));
    let mut b = Vec::new();
    let _ = Value::Dictionary(d).to_writer_binary(&mut b);
    b
}

/// A frame's "t" and "s", and all of it
fn decode(b: &[u8]) -> Option<(String, String, Dictionary)> {
    let d = Value::from_reader(std::io::Cursor::new(b)).ok()?.into_dictionary()?;
    let get = |k: &str| d.get(k).and_then(Value::as_string).unwrap_or("").to_string();
    Some((get("t"), get("s"), d))
}

#[derive(Default)]
struct State {
    /// by socket name
    daemons: BTreeMap<String, (Out, HashSet<String>)>,
    /// the peer's boot, by a number of its connection
    link: Option<(usize, Out)>,
    /// what this device is, and what the peer said it is
    me: Dictionary,
    peer: Dictionary,
    /// messages for this device's daemons, by service, and for the peer
    held: HashMap<String, Vec<Vec<u8>>>,
    out: Vec<Vec<u8>>,
    /// when a service's daemon was last woken
    woken: HashMap<String, Instant>,
}

impl State {
    /// To the peer; messages wait for it, the rest is of no use later
    fn send(&mut self, t: &str, b: Vec<u8>) {
        let sent = self.link.as_ref().is_some_and(|l| l.1.send(&b));
        if !sent && t == "msg" {
            queue(&mut self.out, b);
        }
    }

    /// To this device's daemons with `service`; false: none has it
    fn deliver(&mut self, service: &str, b: &[u8]) -> bool {
        self.daemons.values().filter(|d| d.1.contains(service)).filter(|d| d.0.send(b)).count() > 0
    }

    /// A stream's bytes, to this device's daemon of that name (none: its end is gone, and the stream with it)
    fn stream(&mut self, daemon: &str, b: &[u8]) {
        let of = |n: &str| n.strip_prefix(daemon).is_some_and(|r| r.starts_with('-'));
        for (_, d) in self.daemons.iter().filter(|(n, _)| of(n)) {
            d.0.send(b);
        }
    }

    /// The peer, to one daemon or all of them; and for those that start later, a file they read first (`dir`): a sync can
    /// ask a new daemon for the peer before this has seen its socket
    fn tell(&self, only: Option<&str>, dir: &Path) {
        if self.peer.is_empty() {
            return;
        }
        let b = encode("peer", &self.peer, &[("up", self.link.is_some().into())]);
        if only.is_none() {
            let new = dir.join("peer.new");
            let _ = std::fs::write(&new, &b).and_then(|()| std::fs::rename(new, dir.join("peer.plist")));
        }
        for (_, d) in self.daemons.iter().filter(|d| only.is_none_or(|n| n == d.0)) {
            d.0.send(&b);
        }
    }
}

struct Join {
    inst: Instance,
    root: PathBuf,
    peer_udid: String,
    s: Mutex<State>,
}

impl Join {
    fn dir(&self) -> PathBuf {
        self.root.join(DIR.trim_start_matches('/'))
    }

    /// One daemon's frames, until it is gone
    fn daemon(&self, name: &str, mut s: UnixStream) {
        while let Ok(b) = read_frame(&mut s) {
            let Some((t, service, d)) = decode(&b) else { continue };
            let mut st = self.s.lock().unwrap();
            match t.as_str() {
                "svc" => {
                    for b in st.held.remove(&service).unwrap_or_default() {
                        if let Some(d) = st.daemons.get(name) {
                            d.0.send(&b);
                        }
                    }
                    if let Some(d) = st.daemons.get_mut(name) {
                        d.1.insert(service);
                    }
                }
                "hello" => {
                    st.me.extend(d.into_iter().filter(|(k, _)| k != "t"));
                    let info = encode("info", &st.me, &[]);
                    st.send("info", info);
                }
                _ => st.send(&t, b),
            }
        }
        self.s.lock().unwrap().daemons.remove(name);
    }

    /// The daemons' sockets as they come; what waits for a daemon wakes it (every 10 s until it is there)
    fn daemons(self: &Arc<Self>, alive: &AtomicBool) {
        let dir = self.dir();
        self.s.lock().unwrap().tell(None, &dir);
        while alive.load(Ordering::SeqCst) {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !name.ends_with(".sock") || self.s.lock().unwrap().daemons.contains_key(&name) {
                    continue;
                }
                let Ok(s) = crate::ax::connect_nb(&e.path()) else {
                    // (its process ended; one that is about to listen is seen at the next look)
                    if e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t > Duration::from_secs(5)) {
                        let _ = std::fs::remove_file(e.path());
                    }
                    continue;
                };
                let Ok(r) = s.try_clone() else { continue };
                let mut st = self.s.lock().unwrap();
                st.daemons.insert(name.clone(), (Out::new(s), HashSet::new()));
                st.tell(Some(&name), &dir);
                drop(st);
                let me = self.clone();
                std::thread::spawn(move || me.daemon(&name, r));
            }
            let wake: Vec<String> = {
                let mut st = self.s.lock().unwrap();
                let due = |st: &State, s: &String| st.woken.get(s).is_none_or(|t| t.elapsed() > Duration::from_secs(10));
                let v: Vec<String> = st.held.keys().filter(|s| due(&st, s)).cloned().collect();
                st.woken.extend(v.iter().map(|s| (s.clone(), Instant::now())));
                v
            };
            for s in wake {
                let data = self.root.join(super::guest::HOME.trim_start_matches('/'));
                std::thread::spawn(move || {
                    let _ = crate::openurl::request(&data, "xpcping", &serde_json::json!({"service": format!("{s}-idswake")}), Duration::from_secs(8));
                });
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    /// The peer's boot, until it is gone. A connection is the peer once it said what it is: others only look whether this
    /// device listens (crate::pairs::listening).
    fn peer(&self, s: UnixStream) {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let Ok(mut r) = s.try_clone() else { return };
        let (link, out) = (NEXT.fetch_add(1, Ordering::Relaxed), Out::new(s));
        let hello = encode("info", &self.s.lock().unwrap().me, &[]);
        out.send(&hello);
        while let Ok(b) = read_frame(&mut r) {
            let Some((t, service, mut d)) = decode(&b) else { continue };
            let mut st = self.s.lock().unwrap();
            match t.as_str() {
                "info" if d.get("uuid").and_then(Value::as_string) == Some(&self.peer_udid) => {
                    d.remove("t");
                    if st.peer != d {
                        let _ = plist::to_file_xml(note(&self.inst), &d);
                        st.peer = d;
                    }
                    if !st.link.as_ref().is_some_and(|l| l.0 == link) {
                        eprintln!("retail: paired with {}", st.peer.get("name").and_then(Value::as_string).unwrap_or("?"));
                        st.link = Some((link, out.clone()));
                    }
                    for b in std::mem::take(&mut st.out) {
                        st.send("msg", b);
                    }
                    st.tell(None, &self.dir());
                }
                "msg" => {
                    if !st.deliver(&service, &b) {
                        queue(st.held.entry(service).or_default(), b);
                    }
                }
                "ack" => drop(st.deliver(&service, &b)),
                "sock" => st.stream(&service, &b),
                _ => {}
            }
        }
        let mut st = self.s.lock().unwrap();
        if st.link.as_ref().is_some_and(|l| l.0 == link) {
            st.link = None;
            st.tell(None, &self.dir());
        }
    }
}

/// Joins the running device (`root`: its root here) with its pair's other one while `alive`
pub fn serve(inst: Instance, fw: &super::Firmware, root: PathBuf, alive: Arc<AtomicBool>) {
    let Some((phone, peer_udid)) = of(&inst) else { return };
    let me = [("uuid", &*inst.udid), ("name", &*inst.name), ("model", fw.model_id), ("os", fw.version), ("build", fw.build)];
    let state = State { me: me.into_iter().map(|(k, v)| (k.to_string(), Value::from(v))).collect(), peer: known(&inst).unwrap_or_default(), ..Default::default() };
    let sock = |udid: &str| crate::pairs::sock_dir().join(format!("{udid}.sock"));
    let (own, theirs) = (sock(&inst.udid), sock(&peer_udid));
    let _ = std::fs::create_dir_all(crate::pairs::sock_dir());
    let _ = std::fs::remove_file(&own);
    let join = Arc::new(Join { inst, root, peer_udid, s: Mutex::new(state) });
    let listener = match UnixListener::bind(&own) {
        Ok(l) => l,
        Err(e) => return eprintln!("retail: {}: {e}", own.display()),
    };
    {
        let join = join.clone();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let join = join.clone();
                // (the iPhone's is there to be looked at)
                if !phone {
                    std::thread::spawn(move || join.peer(s));
                }
            }
        });
    }
    if phone {
        let (join, alive) = (join.clone(), alive.clone());
        std::thread::spawn(move || {
            while alive.load(Ordering::SeqCst) {
                if let Ok(s) = UnixStream::connect(&theirs) {
                    join.peer(s);
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    }
    join.daemons(&alive);
    let _ = std::fs::remove_file(own);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message waits for its service's daemon and comes in order; one to a peer that is off waits for it
    #[test]
    fn messages_wait_for_who_takes_them() {
        let (a, mut b) = UnixStream::pair().unwrap();
        let mut st = State::default();
        let msg = |n: i64| encode("msg", &Dictionary::new(), &[("s", "svc".into()), ("n", n.into())]);
        assert!(!st.deliver("svc", &msg(1)));
        st.daemons.insert("wcd-1.sock".into(), (Out::new(a), HashSet::from(["svc".to_string()])));
        assert!(st.deliver("svc", &msg(2)));
        let (t, s, d) = decode(&read_frame(&mut b).unwrap()).unwrap();
        assert_eq!((t.as_str(), s.as_str(), d["n"].as_signed_integer()), ("msg", "svc", Some(2)));
        st.send("msg", msg(3));
        st.send("ack", msg(4));
        assert_eq!(st.out.len(), 1);
        let state = |n: i64, app: &str| encode("msg", &Dictionary::new(), &[("s", "svc".into()), ("sub", app.into()), ("one", "state".into()), ("n", n.into())]);
        for b in [state(5, "a"), state(6, "b"), state(7, "a")] {
            st.send("msg", b);
        }
        let kept: Vec<_> = st.out.iter().map(|b| decode(b).unwrap().2["n"].as_signed_integer()).collect();
        assert_eq!(kept, [Some(3), Some(6), Some(7)]);
    }
}
