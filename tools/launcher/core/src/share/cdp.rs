//! `x86sim inspect --cdp`: a device's web pages for the tools that speak the Chrome DevTools Protocol (Playwright's
//! connectOverCDP, Puppeteer's connect, Chrome DevTools MCP), translated to WebKit's inspector protocol
//! (crate::rwi::Session). Loopback only, for this user's own programs and never a web page (server::local_owner).
//!
//! - `GET /json/version`, `/json/list` (`/json`): as Chrome's
//! - `/devtools/browser/<any>`: the browser's socket (Target.*, a page's commands with its sessionId)
//! - `/devtools/page/<id>`: one page's socket
//!
//! What differs in WebKit: a page that moves to another process gets a new target whose ids start again, so every id
//! a client sees carries its target's number (`<n>|<id>`); there are no isolated worlds to make (a world is another
//! name of the page's own), no Page.navigate (location.href), no Input domain and no box model (cdp.js, in the page:
//! its events are not `isTrusted`). A command WebKit has nothing for is an error, never a silent success, but for the
//! ones clients send at their start that change nothing here (`NOTHING`).
use super::server::{self, error, json_resp, Req};
use super::ws;
use crate::instance::Instance;
use crate::rwi::{self, WebPage};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const JS: &str = include_str!("cdp.js");
/// How long WebKit may take for a command that doesn't run the page's code for long
const ANSWER: Duration = Duration::from_secs(15);
const NAVIGATION: Duration = Duration::from_secs(60);
/// Safari's page for an address it can't open
const ERROR_PAGE: &str = "data:text/html,";
const GONE: &str = "Cannot find context with specified id";
/// A page's binding (Runtime.addBinding) calls out through its console, marked so
const BINDING: &str = "x86sim-cdp-binding";

/// Accepted and ignored: the device is a real screen with its own size, touch and focus, and the rest has no meaning
/// for it
const NOTHING: &[&str] = &[
    "Audits.enable", "Browser.setDownloadBehavior", "CSS.enable", "DOM.disable", "DOM.enable", "Emulation.clearDeviceMetricsOverride",
    "Emulation.setDefaultBackgroundColorOverride", "Emulation.setDeviceMetricsOverride", "Emulation.setFocusEmulationEnabled",
    "Emulation.setTouchEmulationEnabled", "Inspector.enable", "Network.setBypassServiceWorker", "Overlay.enable",
    "Page.setFontFamilies", "Page.setInterceptFileChooserDialog", "Page.stopLoading", "Performance.enable", "Runtime.discardConsoleEntries",
    "Runtime.runIfWaitingForDebugger", "ServiceWorker.enable",
];

/// Serves `inst`'s pages on 127.0.0.1:`port` (0: a free one) until the program ends
pub fn serve(inst: &Instance, port: u16) -> Result<()> {
    let l = TcpListener::bind(("127.0.0.1", port)).with_context(|| format!("127.0.0.1:{port}"))?;
    let port = l.local_addr()?.port();
    // one connection kept: webinspectord exits with its last one, and launchd starts it again only 10 s later
    let mut kept = rwi::Conn::open(inst)?;
    let pages = Pages(Arc::new(Mutex::new(web_pages(inst)?)));
    let (now, of) = (pages.clone(), inst.clone());
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(500));
        // (its news are read, or webinspectord would wait to write more)
        while let Ok(Some(_)) = kept.recv(Duration::from_millis(1)) {}
        // (the device stopped: no pages, until it is back)
        let p = web_pages(&of).or_else(|_| {
            kept = rwi::Conn::open(&of)?;
            web_pages(&of)
        });
        *now.0.lock().unwrap() = p.unwrap_or_default();
    });
    println!("http://127.0.0.1:{port}");
    std::io::stdout().flush()?;
    for s in l.incoming().flatten() {
        let (inst, pages) = (inst.clone(), pages.clone());
        std::thread::spawn(move || route(s, &inst, pages));
    }
    Ok(())
}

fn target_id(p: &WebPage) -> String {
    p.id.replace([':', '/'], "-")
}

/// The device's web pages, as they were half a second ago at most
#[derive(Clone)]
struct Pages(Arc<Mutex<Vec<WebPage>>>);

impl Pages {
    fn now(&self) -> Vec<WebPage> {
        self.0.lock().unwrap().clone()
    }
}

fn web_pages(inst: &Instance) -> Result<Vec<WebPage>> {
    let apps = rwi::targets(inst, Duration::from_secs(3))?;
    Ok(apps.into_iter().flat_map(|a| a.pages).filter(|p| p.kind == "web-page").collect())
}

fn version(inst: &Instance) -> Value {
    let v = inst.ios.split_once(' ').map_or("0", |(_, v)| v);
    json!({"protocolVersion": "1.3", "product": format!("Safari/{v}"), "revision": inst.build, "jsVersion": "",
        "userAgent": ""})
}

fn route(mut s: TcpStream, inst: &Instance, pages: Pages) {
    let Some(req) = s.peer_addr().ok().and_then(|p| server::read_req(&mut s, p)) else { return };
    if !server::local_owner(&req, false) {
        return error(&mut s, 403, "for this user's own tools on this machine only");
    }
    let ws = format!("ws://{}/devtools", req.headers.get("host").map_or("", String::as_str));
    let seg: Vec<&str> = req.path.trim_matches('/').split('/').collect();
    match seg.as_slice() {
        ["json", "version"] => {
            let v = version(inst);
            json_resp(&mut s, 200, &json!({"Browser": v["product"], "Protocol-Version": "1.3", "User-Agent": v["userAgent"], "webSocketDebuggerUrl": format!("{ws}/browser/{}", inst.id)}))
        }
        ["json"] | ["json", "list"] => {
            let page = |p: &WebPage| json!({"id": target_id(p), "type": "page", "title": p.title, "url": p.url, "description": p.app_name, "webSocketDebuggerUrl": format!("{ws}/page/{}", target_id(p))});
            json_resp(&mut s, 200, &pages.now().iter().map(page).collect())
        }
        ["devtools", "browser", _] => client(s, &req, inst, pages, None),
        ["devtools", "page", id] => client(s, &req, inst, pages, Some(id)),
        _ => error(&mut s, 404, "not found"),
    }
}

/// A client's socket until either side goes
fn client(mut s: TcpStream, req: &Req, inst: &Instance, pages: Pages, page: Option<&str>) {
    let Some(key) = req.headers.get("sec-websocket-key") else { return error(&mut s, 400, "not a websocket") };
    let mut b = Bridge { inst: inst.clone(), pages, out: vec![], tabs: vec![], known: vec![], asleep: vec![], sessions: 0, browsers: vec![], auto: None, discover: false };
    b.refresh(None);
    let start = page.map_or(Ok(()), |id| b.attach(id, "page", ""));
    if let Err(e) = start {
        return error(&mut s, 409, format!("{e:#}"));
    }
    b.out.clear();
    let hello = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", ws::accept_key(key));
    let Ok(mut r) = s.try_clone() else { return };
    let _ = s.set_write_timeout(Some(Duration::from_secs(20)));
    let _ = s.set_nodelay(true);
    let _ = r.set_read_timeout(None);
    if s.write_all(hello.as_bytes()).is_err() {
        return;
    }
    let w = Arc::new(Mutex::new(s));
    let (tx, rx) = mpsc::channel::<Value>();
    let pong = w.clone();
    std::thread::spawn(move || loop {
        match ws::read(&mut r) {
            Ok(ws::Msg::Text(t)) => {
                if serde_json::from_str(&t).ok().and_then(|v| tx.send(v).ok()).is_none() {
                    break;
                }
            }
            Ok(ws::Msg::Ping(p)) => {
                let _ = ws::write(&mut *pong.lock().unwrap(), 0xa, &p);
            }
            Ok(ws::Msg::Close) | Err(_) => break,
            Ok(_) => {}
        }
    });
    loop {
        // (a command at once; with none, the pages' own messages, a few ms each)
        let m = if b.tabs.is_empty() { rx.recv_timeout(Duration::from_millis(50)).map_err(|e| e == mpsc::RecvTimeoutError::Disconnected) } else { rx.try_recv().map_err(|e| e == mpsc::TryRecvError::Disconnected) };
        match m {
            Ok(m) => b.command(m),
            Err(true) => break,
            Err(false) => b.pump(),
        }
        b.refresh(None);
        let mut w = w.lock().unwrap();
        if std::mem::take(&mut b.out).iter().any(|m| ws::write(&mut *w, 1, m.to_string().as_bytes()).is_err()) {
            break;
        }
    }
    let _ = w.lock().unwrap().shutdown(std::net::Shutdown::Both);
}

/// One client's connection
struct Bridge {
    inst: Instance,
    pages: Pages,
    out: Vec<Value>,
    /// the pages attached to
    tabs: Vec<Tab>,
    /// the pages there are
    known: Vec<WebPage>,
    /// the ones that didn't answer: tabs iOS suspended
    asleep: Vec<String>,
    sessions: u32,
    /// more sessions with the browser itself (Target.attachToBrowserTarget)
    browsers: Vec<String>,
    /// Target.setAutoAttach on the browser: attach to pages as they come; true: to the "tab" around each (Puppeteer)
    auto: Option<bool>,
    discover: bool,
}

/// A session of the client with a page (`tab`: with the "tab" target around it, which only leads to the page)
struct Sess {
    id: String,
    tab: bool,
    /// the domains it enabled
    on: HashSet<&'static str>,
}

struct Tab {
    id: String,
    s: rwi::Session,
    sessions: Vec<Sess>,
    /// the page's WebKit target now, and each one's number
    cur: String,
    targets: Vec<String>,
    next: i64,
    /// messages read while a command waited for its answer (the command each answers)
    queue: Vec<(Option<i64>, String)>,
    /// commands of the client WebKit is still to answer
    waiting: HashMap<i64, (String, Value, Later)>,
    /// Page.navigate: answered once the page is there
    nav: Option<Nav>,
    /// the page's document is there since, but not yet its JavaScript context
    bare: Option<Instant>,
    /// the page's address was asked for
    asked: Instant,
    /// set in every target the page gets (method, parameters)
    sticky: Vec<(&'static str, Value)>,
    scripts: Vec<(String, String)>,
    worlds: Vec<String>,
    /// (name, world)
    bindings: Vec<(String, Option<String>)>,
    contexts: Vec<Ctx>,
    next_context: i64,
    /// the frames (main first): CDP's Frame
    frames: Vec<Value>,
    main: HashMap<usize, String>,
    /// a document's request → its loader (the request's id in CDP) and address
    documents: HashMap<String, (String, String)>,
    /// iframe elements: node id → frame
    owners: HashMap<i64, String>,
    dom: bool,
    loading: HashSet<String>,
    dcl: bool,
    loaded: bool,
    idle: Option<Instant>,
    last_console: Value,
    /// events for the sessions (one, or all that enabled the domain)
    events: Vec<(Option<String>, &'static str, String, Value)>,
}

/// A Page.navigate to answer
struct Nav {
    sess: String,
    id: Value,
    url: String,
    at: Instant,
}

struct Ctx {
    id: i64,
    target: usize,
    webkit: i64,
    frame: String,
    world: Option<String>,
    global: Option<String>,
}

/// What an answer of WebKit is still to become
enum Later {
    /// a RemoteObject, as is
    Object,
    /// Runtime.evaluate with awaitPromise: a promise is awaited, another object fetched by value if asked
    Await(bool),
    /// the page's own address, asked by the bridge
    Url,
}

fn unserializable(o: &mut Value) {
    let d = o["description"].as_str().unwrap_or("").to_string();
    if o["type"] == "bigint" || (o["type"] == "number" && (o["value"].is_null() || d == "-0")) {
        o["unserializableValue"] = json!(d);
        o.as_object_mut().unwrap().remove("value");
    }
}

fn opt_bool(p: &Value, k: &str) -> bool {
    p[k].as_bool().unwrap_or(false)
}

fn text<'a>(p: &'a Value, k: &str) -> Result<&'a str> {
    p[k].as_str().with_context(|| format!("Invalid parameters: {k}: string value expected"))
}

fn secs() -> f64 {
    // (a clock of its own: clients only compare times)
    crate::now()
}

fn ax_value(kind: &str, v: impl Into<Value>) -> Value {
    json!({"type": kind, "value": v.into()})
}

impl Tab {
    fn open(inst: &Instance, page: &WebPage, wait: Duration) -> Result<Tab> {
        let mut t = Tab {
            id: target_id(page),
            s: rwi::Session::open(inst, page)?,
            sessions: vec![],
            cur: String::new(),
            targets: vec![],
            next: 1,
            queue: vec![],
            waiting: HashMap::new(),
            nav: None,
            bare: None,
            asked: Instant::now(),
            sticky: ["Inspector.enable", "Page.enable", "Runtime.enable", "Network.enable", "Console.enable"].map(|m| (m, json!({}))).into(),
            scripts: vec![],
            worlds: vec![],
            bindings: vec![],
            contexts: vec![],
            next_context: 1,
            frames: vec![],
            main: HashMap::new(),
            documents: HashMap::new(),
            owners: HashMap::new(),
            dom: false,
            loading: HashSet::new(),
            dcl: true,
            loaded: true,
            idle: None,
            last_console: Value::Null,
            events: vec![],
        };
        // (a tab iOS suspended doesn't until it is in front again)
        let end = Instant::now() + wait;
        while t.cur.is_empty() {
            ensure!(Instant::now() < end, "{} doesn't answer the inspector", page.url);
            if let Some(m) = t.s.recv(Duration::from_millis(500))? {
                t.message(&m);
            }
        }
        let first = t.post(t.target(), "Runtime.evaluate", json!({"expression": "1"}))?;
        t.answer_by(first, end).with_context(|| page.url.clone())?;
        // a page of another site comes in a new process: held at its start until it has the settings, to miss no request
        t.tell("Target.setPauseOnStart", json!({"pauseOnStart": true}))?;
        for (m, p) in t.sticky.clone() {
            // (an older WebKit may lack one)
            let _ = t.call(m, p);
        }
        let tree = t.call("Page.getResourceTree", json!({}))?["frameTree"].clone();
        t.main.insert(t.target(), tree["frame"]["id"].as_str().unwrap_or("").into());
        t.add_frames(&tree, None);
        t.drain();
        t.loaded = t.call("Runtime.evaluate", json!({"expression": "document.readyState", "returnByValue": true}))?["result"]["value"] == "complete";
        t.dcl = t.loaded;
        t.drain();
        t.events.clear();
        Ok(t)
    }

    fn target(&self) -> usize {
        self.targets.iter().position(|t| *t == self.cur).unwrap_or(0)
    }

    /// Sends a command to a target; its id
    fn post(&mut self, target: usize, method: &str, params: Value) -> Result<i64> {
        let t = self.targets.get(target).filter(|t| !t.is_empty()).context(GONE)?.clone();
        let inner = json!({"id": self.next, "method": method, "params": params}).to_string();
        self.tell("Target.sendMessageToTarget", json!({"targetId": t, "message": inner}))
    }

    /// Sends a command to the page around its targets; its id
    fn tell(&mut self, method: &str, params: Value) -> Result<i64> {
        self.next += 1;
        self.s.send(&json!({"id": self.next - 1 + (1 << 40), "method": method, "params": params}).to_string())?;
        Ok(self.next - 1)
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.call_in(self.target(), method, params)
    }

    fn call_in(&mut self, target: usize, method: &str, params: Value) -> Result<Value> {
        let id = self.post(target, method, params)?;
        self.answer(id)
    }

    /// The answer of a command posted; what else comes first is kept for `drain`
    fn answer(&mut self, id: i64) -> Result<Value> {
        self.answer_by(id, Instant::now() + ANSWER)
    }

    fn answer_by(&mut self, id: i64, end: Instant) -> Result<Value> {
        let inner = |m: &str| -> Option<Value> {
            let v: Value = serde_json::from_str(m).ok()?;
            serde_json::from_str(v["params"]["message"].as_str()?).ok()
        };
        let mut found = self.queue.iter().position(|q| q.0 == Some(id)).and_then(|i| inner(&self.queue.remove(i).1));
        while found.is_none() {
            let left = end.saturating_duration_since(Instant::now());
            ensure!(!left.is_zero(), "WebKit gave no answer");
            if let Some(m) = self.s.recv(left)? {
                let v = inner(&m);
                let of = v.as_ref().and_then(|v| v["id"].as_i64());
                if of == Some(id) {
                    found = v;
                } else {
                    self.queue.push((of, m));
                }
            }
        }
        let r = found.unwrap_or_default();
        ensure!(r["error"].is_null(), "{}", webkit_error(&r));
        Ok(r["result"].clone())
    }

    /// Many commands' answers, some in flight at a time (all at once, neither side would read the other's)
    fn call_all(&mut self, target: usize, method: &str, params: Vec<Value>) -> Result<Vec<Value>> {
        let mut out = vec![];
        for some in params.chunks(64) {
            let ids = some.iter().map(|p| self.post(target, method, p.clone())).collect::<Result<Vec<_>>>()?;
            for id in ids {
                out.push(self.answer(id).unwrap_or_default());
            }
        }
        Ok(out)
    }

    fn drain(&mut self) {
        while !self.queue.is_empty() {
            for (_, m) in std::mem::take(&mut self.queue) {
                self.message(&m);
            }
        }
    }

    fn emit(&mut self, domain: &'static str, method: &str, params: Value) {
        self.events.push((None, domain, method.into(), params));
    }

    fn message(&mut self, m: &str) {
        let Ok(v) = serde_json::from_str::<Value>(m) else { return };
        let p = &v["params"];
        match v["method"].as_str().unwrap_or("") {
            "Target.targetCreated" if p["targetInfo"]["type"].as_str().is_none_or(|t| t == "page") => {
                let Some(id) = p["targetInfo"]["targetId"].as_str() else { return };
                self.targets.push(id.into());
                if p["targetInfo"]["isProvisional"] == true {
                    for (m, p) in self.sticky.clone() {
                        let _ = self.post(self.targets.len() - 1, m, p);
                    }
                } else {
                    self.cur = id.into();
                }
                if p["targetInfo"]["isPaused"] == true {
                    let _ = self.tell("Target.resume", json!({"targetId": id}));
                }
            }
            "Target.didCommitProvisionalTarget" => {
                self.cur = p["newTargetId"].as_str().unwrap_or("").into();
                self.dom = false;
            }
            "Target.targetDestroyed" => {
                for t in self.targets.iter_mut().filter(|t| Some(t.as_str()) == p["targetId"].as_str()) {
                    t.clear();
                }
            }
            "Target.dispatchMessageFromTarget" => {
                let Some(n) = self.targets.iter().position(|t| Some(t.as_str()) == p["targetId"].as_str()) else { return };
                let Ok(inner) = serde_json::from_str::<Value>(p["message"].as_str().unwrap_or("")) else { return };
                match inner["id"].as_i64() {
                    Some(id) => {
                        if let Some(w) = self.waiting.remove(&id) {
                            self.finish(n, w, inner);
                        }
                    }
                    None => self.event(n, inner["method"].as_str().unwrap_or(""), &inner["params"]),
                }
            }
            _ => {}
        }
    }

    // --- ids

    fn frame(&self, n: usize, id: &str) -> String {
        if self.main.get(&n).is_none_or(|m| m == id) { self.id.clone() } else { format!("{n}|{id}") }
    }

    /// WebKit's ids as the client sees them
    fn outward(&self, n: usize, v: &Value) -> Value {
        match v {
            Value::Array(a) => a.iter().map(|v| self.outward(n, v)).collect(),
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| {
                        let v = match (k.as_str(), v) {
                            ("value", v) => v.clone(),
                            ("frameId" | "parentFrameId", Value::String(s)) => json!(self.frame(n, s)),
                            ("requestId", Value::String(s)) if self.documents.contains_key(s) => json!(format!("{n}|{}", self.documents[s].0)),
                            ("objectId" | "requestId" | "loaderId", Value::String(s)) => json!(format!("{n}|{s}")),
                            (_, v) => self.outward(n, v),
                        };
                        (k.clone(), v)
                    })
                    .collect(),
            ),
            v => v.clone(),
        }
    }

    /// A client's id as WebKit's, and the target it is of
    fn inward(&self, id: &str) -> Result<(usize, String)> {
        let (n, id) = id.split_once('|').context("Invalid remote object id")?;
        let n = n.parse().ok().filter(|n: &usize| self.targets.get(*n).is_some_and(|t| !t.is_empty())).context(GONE)?;
        Ok((n, id.into()))
    }

    // --- the page's events

    fn context_event(&mut self, i: usize, only: Option<&str>) {
        let c = &self.contexts[i];
        let kind = if c.world.is_none() { "default" } else { "isolated" };
        let p = json!({"context": {"id": c.id, "uniqueId": c.id.to_string(), "origin": "", "name": c.world.clone().unwrap_or_default(),
            "auxData": {"isDefault": c.world.is_none(), "type": kind, "frameId": c.frame}}});
        self.events.push((only.map(String::from), "Runtime", "Runtime.executionContextCreated".into(), p));
    }

    fn add_context(&mut self, target: usize, webkit: i64, frame: &str, world: Option<String>) -> i64 {
        let id = self.next_context;
        self.next_context += 1;
        self.contexts.push(Ctx { id, target, webkit, frame: frame.into(), world, global: None });
        self.context_event(self.contexts.len() - 1, None);
        id
    }

    fn lifecycle(&mut self, frame: &str, name: &str) {
        let loader = self.frames.iter().find(|f| f["id"] == frame).map_or(Value::Null, |f| f["loaderId"].clone());
        self.emit("Page.lifecycle", "Page.lifecycleEvent", json!({"frameId": frame, "loaderId": loader, "name": name, "timestamp": secs()}));
    }

    fn cdp_frame(&self, n: usize, f: &Value) -> Value {
        let mut c = self.outward(n, f);
        c["id"] = json!(self.frame(n, f["id"].as_str().unwrap_or("")));
        if let Some(p) = f["parentId"].as_str().filter(|p| !p.is_empty()) {
            c["parentId"] = json!(self.frame(n, p));
        }
        for (k, v) in [("domainAndRegistry", json!("")), ("secureContextType", json!("Secure")), ("crossOriginIsolatedContextType", json!("NotIsolated")), ("gatedAPIFeatures", json!([]))] {
            c[k] = v;
        }
        c
    }

    fn add_frames(&mut self, tree: &Value, parent: Option<&str>) {
        let mut f = self.cdp_frame(self.target(), &tree["frame"]);
        if let Some(p) = parent {
            f["parentId"] = json!(p);
        }
        let id = f["id"].as_str().unwrap_or("").to_string();
        self.frames.push(f);
        for c in tree["childFrames"].as_array().into_iter().flatten() {
            self.add_frames(c, Some(&id));
        }
    }

    fn frame_tree(&self, id: &str) -> Value {
        let kids: Vec<Value> = self.frames.iter().filter(|f| f["parentId"] == id).map(|f| self.frame_tree(f["id"].as_str().unwrap_or(""))).collect();
        json!({"frame": self.frames.iter().find(|f| f["id"] == id), "childFrames": kids})
    }

    /// The commands of contexts that are gone, answered so
    fn fail_waiting(&mut self, n: usize) {
        for (_, (s, id, _)) in std::mem::take(&mut self.waiting).into_iter().filter(|w| !w.1 .1.is_null()) {
            self.events.push((Some(s), "", String::new(), json!({"id": id, "error": {"code": -32000, "message": "Execution context was destroyed."}})));
        }
        self.contexts.retain(|c| c.target > n);
    }

    fn navigated(&mut self, n: usize, f: &Value) {
        let raw = f["id"].as_str().unwrap_or("");
        let main = f["parentId"].as_str().is_none_or(str::is_empty);
        if main {
            self.main.insert(n, raw.into());
        }
        let mut c = self.cdp_frame(n, f);
        let id = c["id"].as_str().unwrap_or("").to_string();
        if main {
            self.fail_waiting(n);
            self.frames.clear();
            self.emit("Runtime", "Runtime.executionContextsCleared", json!({}));
            (self.dcl, self.loaded, self.idle, self.bare) = (false, false, None, Some(Instant::now()));
            // (a page from the back-forward cache comes with the address of the one it replaces)
            if let Some((_, (_, u))) = self.documents.iter().find(|(_, d)| f["loaderId"] == d.0.as_str()) {
                if !u.is_empty() && f["url"] != ERROR_PAGE {
                    c["url"] = json!(u.split('#').next());
                }
            }
        } else {
            let (gone, kept): (Vec<Ctx>, Vec<Ctx>) = std::mem::take(&mut self.contexts).into_iter().partition(|c| c.frame == id);
            self.contexts = kept;
            for g in gone {
                self.emit("Runtime", "Runtime.executionContextDestroyed", json!({"executionContextId": g.id, "executionContextUniqueId": g.id.to_string()}));
            }
            if !self.frames.iter().any(|f| f["id"] == id.as_str()) {
                self.emit("Page", "Page.frameAttached", json!({"frameId": id, "parentFrameId": c["parentId"]}));
            }
            self.frames.retain(|f| f["id"] != id.as_str());
        }
        self.frames.push(c.clone());
        self.emit("Page", "Page.frameStartedLoading", json!({"frameId": id}));
        self.lifecycle(&id, "init");
        self.emit("Page", "Page.frameNavigated", json!({"frame": c, "type": "Navigation"}));
        self.lifecycle(&id, "commit");
        if !main && self.loaded {
            self.frame_loaded(&id);
        }
        if let Some(nav) = self.nav.take_if(|_| main) {
            let mut r = json!({"frameId": id, "loaderId": c["loaderId"]});
            if f["url"] == ERROR_PAGE && !nav.url.starts_with("data:") {
                r["errorText"] = json!("net::ERR_FAILED");
            }
            self.events.push((Some(nav.sess), "", String::new(), json!({"id": nav.id, "result": r})));
        }
    }

    fn frame_loaded(&mut self, id: &str) {
        self.lifecycle(id, "DOMContentLoaded");
        self.lifecycle(id, "load");
        self.emit("Page", "Page.frameStoppedLoading", json!({"frameId": id}));
    }

    fn event(&mut self, n: usize, method: &str, p: &Value) {
        // (a target the page has left)
        if n < self.target() {
            return;
        }
        match method {
            "Runtime.executionContextCreated" if p["context"]["type"].as_str().is_none_or(|t| t == "normal") => {
                let c = &p["context"];
                let frame = self.frame(n, c["frameId"].as_str().unwrap_or(""));
                let w = c["id"].as_i64().unwrap_or(0);
                // a context again (Runtime.enable of a target that was there): once
                if self.contexts.iter().any(|c| (c.target, c.webkit) == (n, w)) {
                    return;
                }
                if frame == self.id {
                    self.bare = None;
                }
                self.add_context(n, w, &frame, None);
                for name in self.worlds.clone() {
                    self.add_context(n, w, &frame, Some(name));
                }
            }
            "Page.frameNavigated" => self.navigated(n, &p["frame"]),
            "Page.frameDetached" => {
                let id = self.frame(n, p["frameId"].as_str().unwrap_or(""));
                self.frames.retain(|f| f["id"] != id.as_str());
                self.contexts.retain(|c| c.frame != id);
                self.emit("Page", "Page.frameDetached", json!({"frameId": id, "reason": "remove"}));
            }
            // (WebKit may tell the load first)
            "Page.domContentEventFired" | "Page.loadEventFired" => {
                let ids: Vec<String> = self.frames.iter().rev().map(|f| f["id"].as_str().unwrap_or("").into()).collect();
                if !self.dcl {
                    self.dcl = true;
                    self.emit("Page", "Page.domContentEventFired", json!({"timestamp": secs()}));
                    self.lifecycle(&self.id.clone(), "DOMContentLoaded");
                }
                if method == "Page.loadEventFired" {
                    self.emit("Page", "Page.loadEventFired", json!({"timestamp": secs()}));
                    for id in ids {
                        self.frame_loaded(&id);
                    }
                    self.loaded = true;
                    self.idle = Some(Instant::now());
                }
            }
            "DOM.documentUpdated" => {
                self.dom = false;
                self.owners.clear();
                self.emit("DOM", method, json!({}));
            }
            "DOM.setChildNodes" => self.note_owners(n, &p["nodes"]),
            // (an iframe with a new document comes again, as a new node)
            "DOM.childNodeInserted" => self.note_owners(n, &json!([p["node"]])),
            "Console.messageAdded" => self.console(n, &p["message"]),
            "Console.messageRepeatCountUpdated" => self.console(n, &self.last_console.clone()),
            m if m.starts_with("Network.") => self.network(n, m, p),
            _ => {}
        }
    }

    /// The frames of the iframe elements in WebKit's nodes
    fn note_owners(&mut self, n: usize, nodes: &Value) {
        for x in nodes.as_array().into_iter().flatten() {
            if let (Some(id), Some(f)) = (x["nodeId"].as_i64(), x["contentDocument"]["frameId"].as_str()) {
                let of = self.frame(n, f);
                self.owners.retain(|_, o| *o != of);
                self.owners.insert(id, of);
            }
            self.note_owners(n, &x["children"]);
        }
    }

    fn console(&mut self, n: usize, m: &Value) {
        self.last_console = m.clone();
        let args = m["parameters"].as_array().cloned().unwrap_or_else(|| vec![json!({"type": "string", "value": m["text"]})]);
        let main = |s: &Self, world: &Option<String>| s.contexts.iter().find(|c| c.target == n && c.frame == s.id && c.world == *world).map(|c| c.id);
        if args.first().is_some_and(|a| a["value"] == BINDING) {
            let world = self.bindings.iter().find(|b| args[1]["value"] == b.0.as_str()).and_then(|b| b.1.clone());
            let id = main(self, &world);
            return self.emit("Runtime", "Runtime.bindingCalled", json!({"name": args[1]["value"], "payload": args[2]["value"], "executionContextId": id}));
        }
        // a port WebKit never opens: iOS 26's Safari stays on the page it has
        let unsafe_port = m["text"].as_str().is_some_and(|t| t.starts_with("Not allowed to use restricted network port"));
        if let Some(nav) = self.nav.take_if(|_| unsafe_port) {
            self.events.push((Some(nav.sess), "", String::new(), json!({"id": nav.id, "result": {"frameId": self.id, "errorText": "net::ERR_UNSAFE_PORT"}})));
        }
        let level = m["level"].as_str().unwrap_or("log");
        let at = json!({"url": m["url"].as_str().unwrap_or(""), "scriptId": "0", "functionName": "",
            "lineNumber": m["line"].as_i64().unwrap_or(1).max(1) - 1, "columnNumber": m["column"].as_i64().unwrap_or(1).max(1) - 1});
        let ms = secs() * 1000.0;
        let trace = json!({"callFrames": [at]});
        match m["source"].as_str() {
            Some("console-api") => {
                let mut args = self.outward(n, &json!(args));
                args.as_array_mut().into_iter().flatten().for_each(unserializable);
                let kind = m["type"].as_str().filter(|t| *t != "log").unwrap_or(level);
                let id = main(self, &None);
                self.emit("Runtime", "Runtime.consoleAPICalled", json!({"type": kind, "args": args, "executionContextId": id, "timestamp": ms, "stackTrace": trace}));
            }
            Some("javascript") if level == "error" => {
                let d = json!({"exceptionId": self.next, "text": "Uncaught", "url": at["url"], "lineNumber": at["lineNumber"], "columnNumber": at["columnNumber"],
                    "stackTrace": trace, "exception": {"type": "object", "subtype": "error", "className": "Error", "description": m["text"]}});
                self.emit("Runtime", "Runtime.exceptionThrown", json!({"timestamp": ms, "exceptionDetails": d}));
            }
            source => {
                let level = match level {
                    "log" => "info",
                    "debug" => "verbose",
                    l => l,
                };
                self.emit("Log", "Log.entryAdded", json!({"entry": {"source": source.unwrap_or("other"), "level": level, "text": m["text"], "timestamp": ms, "url": at["url"], "lineNumber": at["lineNumber"]}}));
            }
        }
    }

    fn network(&mut self, n: usize, method: &str, p: &Value) {
        let id = p["requestId"].as_str().unwrap_or("").to_string();
        // (one from the back-forward cache is no "Document": the page's address, with a loader the frame doesn't have yet)
        let of = self.frame(n, p["frameId"].as_str().unwrap_or(""));
        let restored = || p["documentURL"] == p["request"]["url"] && self.frames.iter().any(|f| f["id"] == of.as_str() && f["loaderId"] != format!("{n}|{}", p["loaderId"].as_str().unwrap_or("")).as_str());
        let document = p["type"] == "Document" || restored();
        if method == "Network.requestWillBeSent" {
            if document {
                self.main.entry(n).or_insert_with(|| p["frameId"].as_str().unwrap_or("").into());
                self.documents.insert(id.clone(), (p["loaderId"].as_str().unwrap_or("").into(), p["request"]["url"].as_str().unwrap_or("").into()));
            }
            self.loading.insert(id.clone());
        }
        let mut v = self.outward(n, p);
        match method {
            "Network.requestWillBeSent" => {
                v["wallTime"] = p["walltime"].clone();
                v["redirectHasExtraInfo"] = json!(false);
                v["type"] = json!(p["type"].as_str().unwrap_or("Other"));
                v["request"]["initialPriority"] = json!("Medium");
                v["request"]["referrerPolicy"] = json!("strict-origin-when-cross-origin");
                v["request"]["hasPostData"] = json!(p["request"]["postData"].is_string());
                if p["redirectResponse"].is_object() {
                    v["redirectResponse"] = response(&p["redirectResponse"]);
                }
            }
            "Network.responseReceived" => {
                v["response"] = response(&p["response"]);
                v["hasExtraInfo"] = json!(false);
            }
            "Network.loadingFinished" => {
                v["encodedDataLength"] = json!(p["metrics"]["responseBodyBytesReceived"].as_f64().unwrap_or(0.0));
                v.as_object_mut().unwrap().remove("metrics");
            }
            "Network.loadingFailed" => {
                v["type"] = json!("Other");
            }
            "Network.dataReceived" => {}
            _ => return,
        }
        if matches!(method, "Network.loadingFinished" | "Network.loadingFailed") {
            self.loading.remove(&id);
            if self.loaded && self.loading.is_empty() {
                self.idle = Some(Instant::now());
            }
        }
        self.emit("Network", method, v);
    }

    /// What time brings: the network idle for half a second, a navigation that never came
    fn tick(&mut self) {
        if self.idle.is_some_and(|t| t.elapsed() > Duration::from_millis(500)) && self.loading.is_empty() {
            self.idle = None;
            for f in self.frames.clone() {
                for name in ["networkAlmostIdle", "networkIdle"] {
                    self.lifecycle(f["id"].as_str().unwrap_or(""), name);
                }
            }
        }
        if let Some(nav) = self.nav.take_if(|n| n.at.elapsed() > NAVIGATION) {
            self.events.push((Some(nav.sess), "", String::new(), json!({"id": nav.id, "error": {"code": -32000, "message": "the page did not navigate"}})));
        }
        // a page from the back-forward cache: WebKit tells neither its frames, its contexts (again: a new Runtime.enable) nor a load
        if self.bare.take_if(|t| t.elapsed() > Duration::from_millis(150)).is_some() {
            let n = self.target();
            let mut todo: Vec<Value> = self.call("Page.getResourceTree", json!({})).map(|mut r| r["frameTree"]["childFrames"].take()).into_iter().collect();
            while let Some(kids) = todo.pop() {
                for k in kids.as_array().into_iter().flatten() {
                    self.navigated(n, &k["frame"]);
                    todo.push(k["childFrames"].clone());
                }
            }
            for m in ["Runtime.disable", "Runtime.enable"] {
                let _ = self.call(m, json!({}));
            }
            let state = self.call("Runtime.evaluate", json!({"expression": "document.readyState", "returnByValue": true}));
            self.drain();
            if !self.loaded && state.is_ok_and(|r| r["result"]["value"] == "complete") {
                self.event(n, "Page.loadEventFired", &json!({}));
            }
        }
        // an address the page sets itself (history.pushState, a fragment): WebKit has no event for it
        let watched = self.sessions.iter().any(|s| s.on.contains("Page"));
        if watched && self.loaded && self.nav.is_none() && self.asked.elapsed() > Duration::from_millis(250) {
            self.asked = Instant::now();
            if let Ok(id) = self.post(self.target(), "Runtime.evaluate", json!({"expression": "location.href", "returnByValue": true})) {
                self.waiting.insert(id, (String::new(), Value::Null, Later::Url));
            }
        }
    }

    fn moved(&mut self, now: &str) {
        let Some(f) = self.frames.iter_mut().find(|f| f["id"] == self.id.as_str()) else { return };
        let was = format!("{}{}", f["url"].as_str().unwrap_or(""), f["urlFragment"].as_str().unwrap_or(""));
        if now != was && was != ERROR_PAGE {
            f["url"] = json!(now);
            f.as_object_mut().unwrap().remove("urlFragment");
            self.emit("Page", "Page.navigatedWithinDocument", json!({"frameId": self.id, "url": now, "navigationType": "historyApi"}));
        }
    }

    // --- the page's JavaScript

    /// The global object of a context (None: the page's own), to call functions on
    fn global(&mut self, context: Option<i64>) -> Result<(usize, String)> {
        let i = match context {
            Some(id) => self.contexts.iter().position(|c| c.id == id),
            None => self.contexts.iter().position(|c| c.target == self.target() && c.frame == self.id && c.world.is_none()),
        };
        let i = i.context(GONE)?;
        let (target, webkit) = (self.contexts[i].target, self.contexts[i].webkit);
        if self.contexts[i].global.is_none() {
            let r = self.call_in(target, "Runtime.evaluate", json!({"expression": "globalThis", "contextId": webkit}))?;
            self.contexts[i].global = r["result"]["objectId"].as_str().map(String::from);
        }
        Ok((target, self.contexts[i].global.clone().context(GONE)?))
    }

    /// One of cdp.js's functions, on an object (its first argument) or in the page's main frame
    fn js(&mut self, object: Option<(usize, String)>, name: &str, args: Value) -> Result<Value> {
        let own = object.is_some();
        let (target, id) = object.map_or_else(|| self.global(None), Ok)?;
        let f = format!("function(...a) {{ const lib = {JS}; return lib.{name}({}...a); }}", if own { "this, " } else { "" });
        let args: Vec<Value> = args.as_array().into_iter().flatten().map(|a| json!({"value": a})).collect();
        let r = self.call_in(target, "Runtime.callFunctionOn", json!({"objectId": id, "functionDeclaration": f, "arguments": args, "returnByValue": true, "emulateUserGesture": true}))?;
        ensure!(r["wasThrown"] != true, "{}", r["result"]["description"].as_str().unwrap_or("the page's code failed"));
        Ok(r["result"]["value"].clone())
    }

    /// The object a DOM command means: objectId, or a node's id
    fn object(&mut self, p: &Value) -> Result<(usize, String)> {
        if let Some(o) = p["objectId"].as_str() {
            return self.inward(o);
        }
        let node = p["backendNodeId"].as_i64().or(p["nodeId"].as_i64()).context("Either nodeId, backendNodeId or objectId must be specified")?;
        let r = self.call("DOM.resolveNode", json!({"nodeId": node})).context("No node with given id found")?;
        Ok((self.target(), r["object"]["objectId"].as_str().context("No node with given id found")?.into()))
    }

    /// The document's nodes known to WebKit's DOM domain (a node's id needs that)
    fn document(&mut self) -> Result<()> {
        if !self.dom {
            let root = self.call("DOM.getDocument", json!({}))?["root"].clone();
            self.note_owners(self.target(), &json!([root]));
            self.dom = true;
        }
        Ok(())
    }

    fn node_id(&mut self, p: &Value) -> Result<i64> {
        if let Some(n) = p["backendNodeId"].as_i64().or(p["nodeId"].as_i64()) {
            return Ok(n);
        }
        self.document()?;
        let (t, o) = self.object(p)?;
        self.call_in(t, "DOM.requestNode", json!({"objectId": o}))?["nodeId"].as_i64().filter(|n| *n != 0).context("Node is not in the document")
    }

    /// An answer that is a RemoteObject, for the client, or the next step to it
    fn finish(&mut self, n: usize, (sess, id, later): (String, Value, Later), answer: Value) {
        let mut next = None;
        let r = &answer["result"];
        let o = &r["result"];
        if let Later::Url = later {
            return if n == self.target() && self.loaded { self.moved(o["value"].as_str().unwrap_or("")) };
        }
        if let (Later::Await(by_value), Some(object), false) = (&later, o["objectId"].as_str(), r["wasThrown"] == true) {
            if o["className"] == "Promise" {
                next = Some(("Runtime.awaitPromise", json!({"promiseObjectId": object, "returnByValue": by_value})));
            } else if *by_value {
                next = Some(("Runtime.callFunctionOn", json!({"objectId": object, "functionDeclaration": "function() { return this; }", "returnByValue": true})));
            }
        }
        if let Some((m, p)) = next {
            if let Ok(k) = self.post(n, m, p) {
                self.waiting.insert(k, (sess, id, Later::Object));
            }
            return;
        }
        let v = if answer["error"].is_null() {
            let mut o = self.outward(n, o);
            unserializable(&mut o);
            let mut v = json!({"result": o});
            if r["wasThrown"] == true {
                v["exceptionDetails"] = json!({"exceptionId": self.next, "text": "Uncaught", "lineNumber": 0, "columnNumber": 0, "exception": v["result"]});
            }
            json!({"id": id, "result": v})
        } else {
            json!({"id": id, "error": {"code": -32000, "message": webkit_error(&answer)}})
        };
        self.events.push((Some(sess), "", String::new(), v));
    }

    fn call_function(&mut self, p: &Value) -> Result<(i64, Later)> {
        let (target, object) = match p["objectId"].as_str() {
            Some(o) => self.inward(o)?,
            None => self.global(p["executionContextId"].as_i64())?,
        };
        let mut f = text(p, "functionDeclaration")?.to_string();
        let mut args = p["arguments"].as_array().cloned().unwrap_or_default();
        let mut special = vec![];
        for (i, a) in args.iter_mut().enumerate() {
            if let Some(o) = a["objectId"].as_str() {
                let (t, o) = self.inward(o)?;
                ensure!(t == target, GONE);
                *a = json!({"objectId": o});
            } else if let Some(u) = a["unserializableValue"].as_str() {
                ensure!(matches!(u, "NaN" | "Infinity" | "-Infinity" | "-0") || u.strip_suffix('n').is_some_and(|d| d.trim_start_matches('-').bytes().all(|b| b.is_ascii_digit())), "Invalid unserializableValue");
                special.push(format!("a[{i}] = {u};"));
                *a = json!({"value": null});
            }
        }
        if !special.is_empty() {
            f = format!("function(...a) {{ {} return ({f}\n).apply(this, a); }}", special.concat());
        }
        let q = json!({"objectId": object, "functionDeclaration": f, "arguments": args, "returnByValue": opt_bool(p, "returnByValue"),
            "awaitPromise": opt_bool(p, "awaitPromise"), "emulateUserGesture": opt_bool(p, "userGesture"), "doNotPauseOnExceptionsAndMuteConsole": opt_bool(p, "silent")});
        Ok((self.post(target, "Runtime.callFunctionOn", q)?, Later::Object))
    }

    fn evaluate(&mut self, p: &Value) -> Result<(i64, Later)> {
        let (wait, by_value) = (opt_bool(p, "awaitPromise"), opt_bool(p, "returnByValue"));
        let mut q = json!({"expression": text(p, "expression")?, "returnByValue": by_value && !wait, "includeCommandLineAPI": opt_bool(p, "includeCommandLineAPI"),
            "emulateUserGesture": opt_bool(p, "userGesture"), "doNotPauseOnExceptionsAndMuteConsole": opt_bool(p, "silent")});
        let mut target = self.target();
        if let Some(id) = p["contextId"].as_i64().or_else(|| p["uniqueContextId"].as_str()?.parse().ok()) {
            let c = self.contexts.iter().find(|c| c.id == id).context(GONE)?;
            target = c.target;
            q["contextId"] = json!(c.webkit);
        }
        Ok((self.post(target, "Runtime.evaluate", q)?, if wait { Later::Await(by_value) } else { Later::Object }))
    }

    /// What every document gets before its own scripts
    fn bootstrap(&mut self) -> Result<()> {
        let bind = self.bindings.iter().map(|b| binding(&b.0)).chain(self.scripts.iter().map(|s| format!("{{\n{}\n}}", s.1)));
        let p = json!({"source": bind.collect::<Vec<_>>().join("\n")});
        self.stick("Page.setBootstrapScript", p)
    }

    /// A setting of the page, kept when it moves to another target
    fn stick(&mut self, method: &'static str, p: Value) -> Result<()> {
        self.call(method, p.clone())?;
        self.sticky.retain(|s| s.0 != method || (method == "Page.overrideUserPreference" && s.1["name"] != p["name"]));
        self.sticky.push((method, p));
        Ok(())
    }

    /// A command that is answered at once
    fn page_command(&mut self, sess: &str, method: &str, p: &Value) -> Result<Value> {
        let on = |t: &mut Self, d: &'static str, yes: bool| {
            if let Some(s) = t.sessions.iter_mut().find(|s| s.id == sess) {
                if yes {
                    s.on.insert(d);
                } else {
                    s.on.remove(d);
                }
            }
        };
        let main = self.id.clone();
        Ok(match method {
            "Page.enable" | "Page.disable" => {
                on(self, "Page", method == "Page.enable");
                json!({})
            }
            "Network.enable" | "Network.disable" => {
                on(self, "Network", method == "Network.enable");
                json!({})
            }
            "Log.enable" | "Log.disable" => {
                on(self, "Log", method == "Log.enable");
                json!({})
            }
            "Runtime.disable" => {
                on(self, "Runtime", false);
                json!({})
            }
            "Runtime.enable" => {
                on(self, "Runtime", true);
                for i in 0..self.contexts.len() {
                    self.context_event(i, Some(sess));
                }
                json!({})
            }
            "Page.setLifecycleEventsEnabled" => {
                on(self, "Page.lifecycle", opt_bool(p, "enabled"));
                if opt_bool(p, "enabled") {
                    // as Chrome: what the documents went through already
                    let was = std::mem::take(&mut self.events);
                    for f in self.frames.clone() {
                        let done: &[&str] = if self.loaded { &["init", "commit", "DOMContentLoaded", "load", "networkAlmostIdle", "networkIdle"] } else { &["init", "commit"] };
                        for name in done {
                            self.lifecycle(f["id"].as_str().unwrap_or(""), name);
                        }
                    }
                    let mut now = std::mem::replace(&mut self.events, was);
                    now.iter_mut().for_each(|e| e.0 = Some(sess.into()));
                    self.events.extend(now);
                }
                json!({})
            }
            "Page.bringToFront" => {
                let r = self.call("Runtime.evaluate", json!({"expression": "window.focus(), document.hidden", "returnByValue": true, "emulateUserGesture": true}))?;
                ensure!(r["result"]["value"] != true, "this tab is behind another one: choose it on the device");
                json!({})
            }
            "Page.getFrameTree" => json!({"frameTree": self.frame_tree(&main)}),
            "Page.reload" => {
                self.call("Page.reload", json!({"ignoreCache": opt_bool(p, "ignoreCache")}))?;
                json!({})
            }
            "Page.getNavigationHistory" => {
                // WebKit doesn't tell its history: the entries beside this one, by their distance
                let r = self.call("Runtime.evaluate", json!({"expression": "[globalThis.navigation?.canGoBack ?? history.length > 1, globalThis.navigation?.canGoForward ?? false]", "returnByValue": true}))?;
                let (back, forward) = (r["result"]["value"][0] == true, r["result"]["value"][1] == true);
                let url = self.frames.iter().find(|f| f["id"] == main.as_str()).map_or(Value::Null, |f| f["url"].clone());
                let entry = |id: i64, url: Value| json!({"id": id, "url": url, "userTypedURL": url, "title": "", "transitionType": "other"});
                let mut e = vec![entry(0, url)];
                if back {
                    e.insert(0, entry(-1, json!("")));
                }
                if forward {
                    e.push(entry(1, json!("")));
                }
                json!({"currentIndex": back as i64, "entries": e})
            }
            "Page.navigateToHistoryEntry" => {
                self.call("Runtime.evaluate", json!({"expression": format!("void history.go({})", p["entryId"].as_i64().unwrap_or(0))}))?;
                json!({})
            }
            "Page.createIsolatedWorld" => {
                let (frame, name) = (p["frameId"].as_str().unwrap_or(&main).to_string(), p["worldName"].as_str().unwrap_or("").to_string());
                if let Some(c) = self.contexts.iter().find(|c| c.frame == frame && c.world.as_ref() == Some(&name)) {
                    return Ok(json!({"executionContextId": c.id}));
                }
                let c = self.contexts.iter().find(|c| c.frame == frame && c.world.is_none()).context("No frame for given id found")?;
                let id = self.add_context(c.target, c.webkit, &frame, Some(name));
                json!({"executionContextId": id})
            }
            "Page.addScriptToEvaluateOnNewDocument" => {
                let id = self.next.to_string();
                self.next += 1;
                let source = text(p, "source")?;
                if let Some(w) = p["worldName"].as_str().filter(|w| !w.is_empty() && !self.worlds.iter().any(|x| x == w)) {
                    self.worlds.push(w.into());
                }
                if !source.is_empty() {
                    self.scripts.push((id.clone(), source.into()));
                    self.bootstrap()?;
                    if opt_bool(p, "runImmediately") {
                        self.call("Runtime.evaluate", json!({"expression": source}))?;
                    }
                }
                json!({"identifier": id})
            }
            "Page.removeScriptToEvaluateOnNewDocument" => {
                let n = self.scripts.len();
                self.scripts.retain(|s| p["identifier"] != s.0.as_str());
                if self.scripts.len() != n {
                    self.bootstrap()?;
                }
                json!({})
            }
            "Runtime.addBinding" => {
                let name = text(p, "name")?.to_string();
                if !self.bindings.iter().any(|b| b.0 == name) {
                    self.bindings.push((name.clone(), p["executionContextName"].as_str().map(String::from)));
                    self.bootstrap()?;
                }
                for (t, c) in self.contexts.iter().filter(|c| c.world.is_none()).map(|c| (c.target, c.webkit)).collect::<Vec<_>>() {
                    self.call_in(t, "Runtime.evaluate", json!({"expression": binding(&name), "contextId": c}))?;
                }
                json!({})
            }
            "Runtime.removeBinding" => {
                self.bindings.retain(|b| p["name"] != b.0.as_str());
                self.bootstrap()?;
                json!({})
            }
            "Runtime.getProperties" => {
                let (t, o) = self.inward(text(p, "objectId")?)?;
                let r = self.call_in(t, "Runtime.getProperties", json!({"objectId": o, "ownProperties": opt_bool(p, "ownProperties")}))?;
                let mut v = self.outward_properties(t, &r["properties"]);
                for x in v.as_array_mut().into_iter().flatten() {
                    unserializable(&mut x["value"]);
                }
                json!({"result": v})
            }
            "Runtime.releaseObject" => {
                if let Ok((t, o)) = self.inward(text(p, "objectId")?) {
                    self.post(t, method, json!({"objectId": o}))?;
                }
                json!({})
            }
            "Runtime.releaseObjectGroup" => json!({}),
            "DOM.getDocument" => {
                // (WebKit's ids start again with it)
                let mut root = self.call(method, json!({}))?["root"].clone();
                self.owners.clear();
                self.note_owners(self.target(), &json!([root]));
                self.dom = true;
                backend_ids(&mut root);
                json!({"root": self.outward(self.target(), &root)})
            }
            "DOM.describeNode" => {
                let o = self.object(p)?;
                let mut n = self.js(Some(o), "node", json!([]))?;
                let id = self.node_id(p)?;
                self.drain();
                (n["nodeId"], n["backendNodeId"]) = (json!(id), json!(id));
                if let Some(f) = self.owners.get(&id) {
                    n["frameId"] = json!(f);
                }
                json!({"node": n})
            }
            "DOM.requestNode" => json!({"nodeId": self.node_id(p)?}),
            "DOM.resolveNode" => {
                let (t, o) = self.object(p)?;
                let r = self.call_in(t, "Runtime.callFunctionOn", json!({"objectId": o, "functionDeclaration": "function() { return this; }"}))?;
                json!({"object": self.outward(t, &r["result"])})
            }
            "DOM.getFrameOwner" => {
                let find = |t: &Self| t.owners.iter().find(|(_, f)| p["frameId"] == f.as_str()).map(|(n, _)| *n);
                if find(self).is_none() {
                    // (a node's frame comes with the node)
                    for c in self.contexts.iter().filter(|c| c.world.is_none()).map(|c| c.id).collect::<Vec<_>>() {
                        self.nodes(Some(c), "iframes")?;
                    }
                }
                let n = find(self).context("Frame with the given id was not found.")?;
                json!({"backendNodeId": n, "nodeId": n})
            }
            "DOM.querySelector" | "DOM.querySelectorAll" => self.call(method, json!({"nodeId": p["nodeId"], "selector": p["selector"]}))?,
            "DOM.getOuterHTML" => {
                let n = self.node_id(p)?;
                self.call(method, json!({"nodeId": n}))?
            }
            "DOM.getAttributes" => self.call(method, json!({"nodeId": p["nodeId"]}))?,
            "DOM.setAttributeValue" => self.call(method, json!({"nodeId": p["nodeId"], "name": p["name"], "value": p["value"]}))?,
            "DOM.focus" => {
                let n = self.node_id(p)?;
                self.call(method, json!({"nodeId": n}))?
            }
            "DOM.scrollIntoViewIfNeeded" => {
                let o = self.object(p)?;
                if let Some(e) = self.js(Some(o), "scrollTo", json!([]))?.as_str() {
                    bail!("{e}");
                }
                json!({})
            }
            "DOM.getContentQuads" | "DOM.getBoxModel" => {
                let o = self.object(p)?;
                let q = self.js(Some(o), "quads", json!([]))?;
                if method == "DOM.getContentQuads" {
                    json!({"quads": q})
                } else {
                    let b = q[0].as_array().context("Could not compute box model.")?;
                    let d = |a: usize, c: usize| b[a].as_f64().unwrap_or(0.0) - b[c].as_f64().unwrap_or(0.0);
                    json!({"model": {"content": b, "padding": b, "border": b, "margin": b, "width": d(2, 0).round(), "height": d(5, 1).round()}})
                }
            }
            "Accessibility.enable" | "Accessibility.disable" => json!({}),
            "Accessibility.queryAXTree" => {
                let mut n = self.ax_tree(&main)?;
                n.retain(|n| n["ignored"] != true && ["role", "accessibleName"].iter().zip(["role", "name"]).all(|(k, of)| p[*k].is_null() || p[*k] == n[of]["value"]));
                json!({"nodes": n})
            }
            "Accessibility.getFullAXTree" => json!({"nodes": self.ax_tree(p["frameId"].as_str().unwrap_or(&main))?}),
            "Page.getLayoutMetrics" => self.js(None, "metrics", json!([]))?,
            "Page.captureScreenshot" => {
                let c = &p["clip"];
                let clip = if c.is_object() {
                    json!({"x": c["x"], "y": c["y"], "width": c["width"], "height": c["height"], "coordinateSystem": "Page"})
                } else {
                    let m = self.js(None, "metrics", json!([]))?["cssLayoutViewport"].clone();
                    json!({"x": 0, "y": 0, "width": m["clientWidth"], "height": m["clientHeight"], "coordinateSystem": "Viewport"})
                };
                let r = self.call("Page.snapshotRect", clip)?;
                let png = r["dataURL"].as_str().and_then(|u| u.strip_prefix("data:image/png;base64,")).context("WebKit gave no picture")?;
                match p["format"].as_str() {
                    None | Some("png") => json!({"data": png}),
                    Some("jpeg") => {
                        use base64::Engine;
                        let b64 = base64::engine::general_purpose::STANDARD;
                        let (rgb, w, h) = crate::compare::decode_png(std::io::Cursor::new(b64.decode(png)?))?;
                        json!({"data": b64.encode(crate::ax::jpeg_rgb(&rgb, w as usize, h as usize, p["quality"].as_u64().unwrap_or(80).clamp(1, 100) as u8)?)})
                    }
                    Some(f) => bail!("format {f}: png or jpeg"),
                }
            }
            "Input.dispatchMouseEvent" => self.mouse(text(p, "type")?, p, p, "mouse")?,
            "Input.dispatchTouchEvent" => match text(p, "type")? {
                "touchStart" => self.mouse("mousePressed", &p["touchPoints"][0], &json!({"button": "left", "clickCount": 1}), "touch")?,
                "touchMove" => self.mouse("mouseMoved", &p["touchPoints"][0], &json!({}), "touch")?,
                "touchEnd" => self.js(None, "lift", json!([]))?,
                t => bail!("{t} is not supported"),
            },
            "Input.insertText" => {
                self.js(None, "text", json!([text(p, "text")?]))?;
                json!({})
            }
            "Input.dispatchKeyEvent" => {
                self.js(None, "key", json!([p["type"], p["key"].as_str().unwrap_or(""), p["code"].as_str().unwrap_or(""), p["text"].as_str().unwrap_or(""), p["modifiers"].as_i64().unwrap_or(0)]))?;
                json!({})
            }
            "Emulation.setEmulatedMedia" => {
                self.stick("Page.setEmulatedMedia", json!({"media": p["media"].as_str().unwrap_or("")}))?;
                for f in p["features"].as_array().into_iter().flatten() {
                    let v = match f["value"].as_str().unwrap_or("") {
                        "dark" => Some("Dark"),
                        "light" => Some("Light"),
                        "reduce" => Some("Reduce"),
                        "more" => Some("More"),
                        "no-preference" => Some("NoPreference"),
                        _ => None,
                    };
                    let name = match f["name"].as_str() {
                        Some("prefers-color-scheme") => "PrefersColorScheme",
                        Some("prefers-reduced-motion") => "PrefersReducedMotion",
                        Some("prefers-contrast") => "PrefersContrast",
                        // (one at its default needs nothing)
                        _ if matches!(f["value"].as_str(), None | Some("" | "none")) => continue,
                        n => bail!("the media feature {} can't be set", n.unwrap_or("")),
                    };
                    // (without a value: the device's own again)
                    self.stick("Page.overrideUserPreference", v.map_or(json!({"name": name}), |v| json!({"name": name, "value": v})))?;
                }
                json!({})
            }
            "Emulation.setUserAgentOverride" | "Network.setUserAgentOverride" => {
                self.stick("Page.overrideUserAgent", json!({"value": p["userAgent"]}))?;
                json!({})
            }
            "Network.setExtraHTTPHeaders" => {
                self.stick("Network.setExtraHTTPHeaders", json!({"headers": p["headers"]}))?;
                json!({})
            }
            "Network.setCacheDisabled" => {
                self.stick("Network.setResourceCachingDisabled", json!({"disabled": opt_bool(p, "cacheDisabled")}))?;
                json!({})
            }
            "Network.getResponseBody" => {
                let (t, id) = self.inward(text(p, "requestId")?)?;
                let id = self.documents.iter().find(|(_, l)| l.0 == id).map_or(id.clone(), |(r, _)| r.clone());
                self.call_in(t, method, json!({"requestId": id}))?
            }
            "Network.getCookies" | "Storage.getCookies" => {
                let r = self.call("Page.getCookies", json!({}))?;
                json!({"cookies": r["cookies"].as_array().into_iter().flatten().map(|c| {
                    let mut c = c.clone();
                    let session = opt_bool(&c, "session");
                    c["expires"] = if session { json!(-1) } else { json!(c["expires"].as_f64().unwrap_or(-1000.0) / 1000.0) };
                    c["size"] = json!(c["name"].as_str().map_or(0, str::len) + c["value"].as_str().map_or(0, str::len));
                    c
                }).collect::<Vec<_>>()})
            }
            "Network.setCookies" | "Storage.setCookies" => {
                for c in p["cookies"].as_array().into_iter().flatten() {
                    let url = c["url"].as_str().map(|u| u.split_once("://").map_or(u, |x| x.1).split(['/', ':', '?']).next().unwrap_or(""));
                    let end = c["expires"].as_f64().filter(|e| *e > 0.0);
                    let same = c["sameSite"].as_str().filter(|s| !s.is_empty()).unwrap_or("None");
                    let k = json!({"name": c["name"], "value": c["value"], "domain": c["domain"].as_str().or(url).unwrap_or(""), "path": c["path"].as_str().unwrap_or("/"),
                        "expires": end.unwrap_or(0.0) * 1000.0, "session": end.is_none(), "httpOnly": opt_bool(c, "httpOnly"), "secure": opt_bool(c, "secure"), "sameSite": same});
                    self.call("Page.setCookie", json!({"cookie": k}))?;
                }
                json!({})
            }
            "Storage.clearCookies" | "Network.clearBrowserCookies" => {
                for c in self.call("Page.getCookies", json!({}))?["cookies"].as_array().into_iter().flatten() {
                    let scheme = if opt_bool(c, "secure") { "https" } else { "http" };
                    let url = format!("{scheme}://{}{}", c["domain"].as_str().unwrap_or("").trim_start_matches('.'), c["path"].as_str().unwrap_or("/"));
                    self.call("Page.deleteCookie", json!({"cookieName": c["name"], "url": url}))?;
                }
                json!({})
            }
            "Performance.getMetrics" => json!({"metrics": []}),
            _ => bail!("'{method}' wasn't found"),
        })
    }

    fn mouse(&mut self, kind: &str, at: &Value, p: &Value, pointer: &str) -> Result<Value> {
        let n = |v: &Value, k: &str| v[k].as_f64().unwrap_or(0.0);
        self.js(None, "mouse", json!([kind, n(at, "x"), n(at, "y"), p["button"].as_str().unwrap_or("none"), p["clickCount"].as_i64().unwrap_or(0), n(p, "deltaX"), n(p, "deltaY"), p["modifiers"].as_i64().unwrap_or(0), pointer]))?;
        Ok(json!({}))
    }

    fn outward_properties(&self, n: usize, v: &Value) -> Value {
        // (a property's `value` is a RemoteObject, whose own `value` is the page's data)
        v.as_array()
            .into_iter()
            .flatten()
            .map(|x| {
                let mut x = x.clone();
                for k in ["value", "get", "set", "symbol"] {
                    if x[k].is_object() {
                        x[k] = self.outward(n, &x[k]);
                    } else {
                        x.as_object_mut().map(|o| o.remove(k));
                    }
                }
                x
            })
            .collect()
    }

    /// WebKit's ids of the nodes one of cdp.js's functions gives for a context's document, and that list
    fn nodes(&mut self, context: Option<i64>, name: &str) -> Result<(Vec<i64>, (usize, String))> {
        self.document()?;
        let (target, g) = self.global(context)?;
        let f = format!("function() {{ return ({JS}).{name}(); }}");
        let r = self.call_in(target, "Runtime.callFunctionOn", json!({"objectId": g, "functionDeclaration": f}))?;
        let list = r["result"]["objectId"].as_str().filter(|_| r["wasThrown"] != true).context("the page's nodes can't be read")?.to_string();
        let r = self.call_in(target, "Runtime.getProperties", json!({"objectId": list, "ownProperties": true}))?;
        let each = r["properties"].as_array().into_iter().flatten().filter(|x| x["name"].as_str().is_some_and(|n| n.parse::<usize>().is_ok()));
        let ids = self.call_all(target, "DOM.requestNode", each.map(|x| json!({"objectId": x["value"]["objectId"]})).collect())?;
        let ids = ids.iter().map(|r| r["nodeId"].as_i64().unwrap_or(0)).collect();
        self.drain();
        Ok((ids, (target, list)))
    }

    /// A frame's document as Chrome's accessibility tree: WebKit's own role, label and states of each element
    fn ax_tree(&mut self, frame: &str) -> Result<Vec<Value>> {
        let context = self.contexts.iter().find(|c| c.frame == frame && c.world.is_none()).map(|c| c.id).context("Frame with the given id was not found.")?;
        let (ids, list) = self.nodes(Some(context), "tree")?;
        let facts = self.js(Some(list), "facts", json!([]))?;
        let elements = ids.iter().zip(facts.as_array().into_iter().flatten()).filter(|(_, f)| f["tag"].is_string());
        let mut told = self.call_all(self.target(), "DOM.getAccessibilityPropertiesForNode", elements.map(|(id, _)| json!({"nodeId": id})).collect())?.into_iter();
        let mut nodes: Vec<Value> = vec![];
        let focusable = json!({"name": "focusable", "value": {"type": "booleanOrUndefined", "value": true}});
        for (id, f) in ids.iter().zip(facts.as_array().into_iter().flatten()) {
            let mut a = json!({"nodeId": id.to_string(), "backendDOMNodeId": id, "ignored": false, "properties": [], "childIds": []});
            if let Some(p) = f["parent"].as_u64() {
                let p = &mut nodes[p as usize];
                p["childIds"].as_array_mut().unwrap().push(a["nodeId"].clone());
                a["parentId"] = p["nodeId"].clone();
            }
            (a["role"], a["name"]) = (ax_value("internalRole", f["role"].clone()), ax_value("computedString", f["name"].as_str().unwrap_or("")));
            if f["tag"].is_string() {
                let r = told.next().map(|mut r| r["properties"].take()).unwrap_or_default();
                let known = f["role"].as_str();
                a["ignored"] = json!(known.is_none() && (r["ignored"] == true || r["exists"] == false));
                a["role"] = ax_value("role", known.or(r["role"].as_str().filter(|r| !r.is_empty())).unwrap_or("generic"));
                if f["name"].is_null() {
                    a["name"] = ax_value("computedString", r["label"].as_str().unwrap_or(""));
                }
                if f["value"].as_str().is_some_and(|v| !v.is_empty()) {
                    a["value"] = ax_value("string", f["value"].clone());
                }
                let p = a["properties"].as_array_mut().unwrap();
                // (WebKit names it only for what can have the focus)
                if !r["focused"].is_null() {
                    p.push(focusable.clone());
                }
                for k in ["checked", "disabled", "expanded", "focused", "pressed", "readonly", "required", "selected", "invalid", "headingLevel"] {
                    let v = &r[k];
                    if !v.is_null() && *v != false && *v != "false" {
                        p.push(json!({"name": if k == "headingLevel" { "level" } else { k }, "value": {"type": "string", "value": v}}));
                    }
                }
            } else if f["parent"].is_null() {
                a["properties"] = json!([focusable]);
            }
            nodes.push(a);
        }
        Ok(nodes)
    }
}

fn webkit_error(answer: &Value) -> String {
    let e = answer["error"]["message"].as_str().unwrap_or("WebKit's inspector failed").to_string();
    // (an object of a document that is gone)
    if e.contains("Missing injected script") || e.contains("Could not find InjectedScript") { GONE.into() } else { e }
}

fn binding(name: &str) -> String {
    format!("globalThis[{0}] = (p) => console.debug({1}, {0}, String(p));", json!(name), json!(BINDING))
}

/// WebKit's response as Chrome's
fn response(r: &Value) -> Value {
    let mut o: Map<String, Value> = ["url", "status", "statusText", "headers", "mimeType", "requestHeaders"].iter().filter(|k| !r[**k].is_null()).map(|k| (k.to_string(), r[*k].clone())).collect();
    // (as Chrome: a page from the cache, checked with the server, is the 200 it was)
    if o.get("status") == Some(&json!(304)) {
        (o["status"], o["statusText"]) = (json!(200), json!("OK"));
    }
    o.extend([
        ("charset".into(), json!("")),
        ("connectionReused".into(), json!(false)),
        ("connectionId".into(), json!(0)),
        ("encodedDataLength".into(), json!(0)),
        ("fromDiskCache".into(), json!(r["source"] == "disk-cache")),
        ("protocol".into(), json!("http/1.1")),
        ("securityState".into(), json!("unknown")),
    ]);
    Value::Object(o)
}

fn backend_ids(n: &mut Value) {
    n["backendNodeId"] = n["nodeId"].clone();
    for c in n["children"].as_array_mut().into_iter().flatten() {
        backend_ids(c);
    }
    if n["contentDocument"].is_object() {
        backend_ids(&mut n["contentDocument"]);
    }
}

impl Bridge {
    fn send(&mut self, sess: &str, mut m: Value) {
        if !sess.is_empty() {
            m["sessionId"] = json!(sess);
        }
        self.out.push(m);
    }

    fn info(&self, p: &WebPage, kind: &str) -> Value {
        let id = target_id(p);
        let attached = self.tabs.iter().any(|t| t.id == id);
        json!({"targetId": if kind == "tab" { format!("tab-{id}") } else { id }, "type": kind, "title": p.title, "url": p.url, "attached": attached, "canAccessOpener": false, "browserContextId": "device"})
    }

    /// The pages there are now, told to a client that watches them; `new`: waits for one more
    fn refresh(&mut self, new: Option<Duration>) -> Option<WebPage> {
        let end = new.map(|d| Instant::now() + d);
        loop {
            let now = self.pages.now();
            let was = std::mem::replace(&mut self.known, now.clone());
            for p in was.iter().filter(|p| !now.iter().any(|n| n.id == p.id)) {
                self.gone(p);
            }
            for p in &now {
                match was.iter().find(|w| w.id == p.id) {
                    None if self.discover => {
                        for k in ["tab", "page"] {
                            let i = self.info(p, k);
                            self.send("", json!({"method": "Target.targetCreated", "params": {"targetInfo": i}}));
                        }
                    }
                    Some(w) if (&w.title, &w.url) != (&p.title, &p.url) => self.changed(p),
                    _ => {}
                }
            }
            let fresh: Vec<_> = now.into_iter().filter(|p| !was.iter().any(|w| w.id == p.id)).collect();
            if self.auto.is_some() {
                self.auto_attach(&fresh);
            }
            match (fresh.into_iter().next(), end) {
                (None, Some(e)) if Instant::now() < e => std::thread::sleep(Duration::from_millis(200)),
                (p, _) => return p,
            }
        }
    }

    fn changed(&mut self, p: &WebPage) {
        if self.discover {
            for k in ["tab", "page"] {
                let i = self.info(p, k);
                self.send("", json!({"method": "Target.targetInfoChanged", "params": {"targetInfo": i}}));
            }
        }
    }

    fn gone(&mut self, p: &WebPage) {
        let id = target_id(p);
        if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
            let t = self.tabs.remove(i);
            for s in t.sessions {
                let tid = if s.tab { format!("tab-{id}") } else { id.clone() };
                self.send("", json!({"method": "Target.detachedFromTarget", "params": {"sessionId": s.id, "targetId": tid}}));
            }
        }
        if self.discover {
            for i in [id.clone(), format!("tab-{id}")] {
                self.send("", json!({"method": "Target.targetDestroyed", "params": {"targetId": i}}));
            }
        }
    }

    /// Attaches to a page (its inspector session opened once) as session `sess`
    fn attach(&mut self, id: &str, kind: &str, sess: &str) -> Result<()> {
        let page = self.known.iter().find(|p| target_id(p) == id).cloned().context("No target with given id found")?;
        let i = self.tab(&page)?;
        self.tabs[i].sessions.push(Sess { id: sess.into(), tab: kind == "tab", on: HashSet::new() });
        Ok(())
    }

    /// Attaches and tells the client: on `parent`, the session that asked
    fn attach_told(&mut self, p: &WebPage, kind: &str, parent: &str) -> Result<String> {
        self.sessions += 1;
        let sess = format!("session-{}", self.sessions);
        self.attach(&target_id(p), kind, &sess)?;
        let info = self.info(p, kind);
        self.send(parent, json!({"method": "Target.attachedToTarget", "params": {"sessionId": sess, "targetInfo": info, "waitingForDebugger": false}}));
        Ok(sess)
    }

    fn auto_attach(&mut self, pages: &[WebPage]) {
        self.open(pages);
        let kind = if self.auto == Some(true) { "tab" } else { "page" };
        for p in pages {
            if self.tabs.iter().any(|t| t.id == target_id(p)) {
                let _ = self.attach_told(p, kind, "");
            }
        }
    }

    /// The pages' messages since
    fn pump(&mut self) {
        let mut lost = vec![];
        for t in &mut self.tabs {
            match t.s.recv(Duration::from_millis(4)) {
                Ok(Some(m)) => t.message(&m),
                Ok(None) => {}
                Err(_) => lost.push(t.id.clone()),
            }
            t.drain();
            t.tick();
        }
        self.flush();
        for id in lost {
            if let Some(i) = self.known.iter().position(|p| target_id(p) == id) {
                let p = self.known.remove(i);
                self.gone(&p);
            }
        }
    }

    fn flush(&mut self) {
        let mut out = vec![];
        for t in &mut self.tabs {
            for (only, domain, method, p) in std::mem::take(&mut t.events) {
                if domain.is_empty() {
                    out.push((only.unwrap_or_default(), p));
                    continue;
                }
                for s in t.sessions.iter().filter(|s| only.as_ref().is_none_or(|o| *o == s.id) && s.on.contains(domain)) {
                    out.push((s.id.clone(), json!({"method": method, "params": p})));
                }
            }
        }
        for (s, m) in out {
            self.send(&s, m);
        }
    }

    fn command(&mut self, m: Value) {
        let (id, method, p) = (m["id"].clone(), m["method"].as_str().unwrap_or("").to_string(), &m["params"]);
        let sess = m["sessionId"].as_str().unwrap_or("").to_string();
        let r = self.run(&sess, &id, &method, p);
        // what happened on the way comes before the answer, as in Chrome
        for t in &mut self.tabs {
            t.drain();
        }
        self.flush();
        match r {
            Ok(Some(v)) => self.send(&sess, json!({"id": id, "result": v})),
            Ok(None) => {}
            Err(e) => {
                let e = format!("{e:#}");
                let code = if e.ends_with("wasn't found") { -32601 } else { -32000 };
                self.send(&sess, json!({"id": id, "error": {"code": code, "message": e}}))
            }
        }
    }

    /// A command's answer; None: later
    fn run(&mut self, sess: &str, id: &Value, method: &str, p: &Value) -> Result<Option<Value>> {
        if NOTHING.contains(&method) {
            return Ok(Some(json!({})));
        }
        let tab = self.tabs.iter().position(|t| t.sessions.iter().any(|s| s.id == sess));
        ensure!(tab.is_some() || sess.is_empty() || self.browsers.iter().any(|b| b == sess), "Session with given id not found.");
        if method.starts_with("Target.") || method.starts_with("Browser.") || method == "Page.close" {
            return self.browser(sess, tab, method, p).map(Some);
        }
        // the browser's cookies are any page's
        let i = tab.or(if method.starts_with("Storage.") && !self.known.is_empty() { Some(self.any_tab()?) } else { None }).ok_or_else(|| anyhow!("'{method}' wasn't found"))?;
        let t = &mut self.tabs[i];
        let later = match method {
            "Runtime.evaluate" => t.evaluate(p)?,
            "Runtime.callFunctionOn" => t.call_function(p)?,
            "Runtime.awaitPromise" => {
                let (n, o) = t.inward(text(p, "promiseObjectId")?)?;
                (t.post(n, method, json!({"promiseObjectId": o, "returnByValue": opt_bool(p, "returnByValue")}))?, Later::Object)
            }
            "Page.navigate" => {
                let url = text(p, "url")?;
                ensure!(p["frameId"].as_str().is_none_or(|f| f == t.id), "only the page's main frame can be navigated");
                let r = t.call("Runtime.evaluate", json!({"expression": format!("(() => {{ const u = new URL({0}, location.href), n = u.hash && u.href.split('#')[0] === location.href.split('#')[0]; location.href = u.href; return n; }})()", json!(url)), "returnByValue": true, "emulateUserGesture": true}))?;
                ensure!(r["wasThrown"] != true, "Cannot navigate to invalid URL");
                if r["result"]["value"] == true {
                    let now = t.call("Runtime.evaluate", json!({"expression": "location.href", "returnByValue": true}))?;
                    t.moved(now["result"]["value"].as_str().unwrap_or(url));
                    return Ok(Some(json!({"frameId": t.id})));
                }
                t.nav = Some(Nav { sess: sess.into(), id: id.clone(), url: url.into(), at: Instant::now() });
                return Ok(None);
            }
            _ => return t.page_command(sess, method, p).map(Some),
        };
        t.waiting.insert(later.0, (sess.into(), id.clone(), later.1));
        Ok(None)
    }

    /// The page's inspector session, opened once
    fn tab(&mut self, p: &WebPage) -> Result<usize> {
        if let Some(i) = self.tabs.iter().position(|t| t.id == target_id(p)) {
            return Ok(i);
        }
        self.tabs.push(Tab::open(&self.inst, p, ANSWER)?);
        Ok(self.tabs.len() - 1)
    }

    fn any_tab(&mut self) -> Result<usize> {
        if self.tabs.is_empty() {
            // (one that was still starting may answer now)
            self.asleep.clear();
            self.open(&self.known.clone());
        }
        ensure!(!self.tabs.is_empty(), "no page is open in front");
        Ok(0)
    }

    /// Opens the pages' sessions, all at once: the ones that don't answer cost their wait together
    fn open(&mut self, pages: &[WebPage]) {
        let new: Vec<_> = pages.iter().filter(|p| !self.asleep.contains(&p.id) && !self.tabs.iter().any(|t| t.id == target_id(p))).collect();
        let inst = &self.inst;
        let tabs: Vec<_> = std::thread::scope(|s| {
            let all: Vec<_> = new.iter().map(|p| s.spawn(move || Tab::open(inst, p, Duration::from_secs(3)))).collect();
            all.into_iter().zip(&new).map(|(t, p)| (p.id.clone(), t.join().unwrap_or_else(|_| Err(anyhow!("failed"))))).collect()
        });
        for (id, t) in tabs {
            match t {
                Ok(t) => self.tabs.push(t),
                Err(e) => {
                    eprintln!("x86sim inspect: {e:#}");
                    self.asleep.push(id);
                }
            }
        }
    }

    /// Browser.* and Target.*
    fn browser(&mut self, sess: &str, tab: Option<usize>, method: &str, p: &Value) -> Result<Value> {
        let own = tab.map(|i| self.tabs[i].id.clone());
        let wanted = p["targetId"].as_str().map(|t| t.trim_start_matches("tab-").to_string()).or(own.clone());
        let page = self.known.iter().find(|k| wanted.as_ref() == Some(&target_id(k))).cloned();
        let found = || page.clone().context("No target with given id found");
        Ok(match method {
            "Browser.getVersion" => {
                let mut v = version(&self.inst);
                if let Ok(i) = self.any_tab() {
                    v["userAgent"] = self.tabs[i].call("Runtime.evaluate", json!({"expression": "navigator.userAgent", "returnByValue": true}))?["result"]["value"].take();
                }
                v
            }
            "Target.getBrowserContexts" => json!({"browserContextIds": []}),
            "Target.setDiscoverTargets" => {
                self.discover = opt_bool(p, "discover");
                if self.discover {
                    for k in self.known.clone() {
                        for kind in ["tab", "page"] {
                            let i = self.info(&k, kind);
                            self.send("", json!({"method": "Target.targetCreated", "params": {"targetInfo": i}}));
                        }
                    }
                }
                json!({})
            }
            "Target.setAutoAttach" => {
                let on = opt_bool(p, "autoAttach");
                match tab {
                    // the "tab" target's only child: its page
                    Some(i) => {
                        if on && self.tabs[i].sessions.iter().any(|s| s.id == sess && s.tab) {
                            self.attach_told(&found()?, "page", sess)?;
                        }
                    }
                    None => {
                        let first = on && self.auto.is_none();
                        self.auto = on.then(|| p["filter"].as_array().into_iter().flatten().any(|f| f["type"] == "page" && f["exclude"] == true));
                        if first {
                            self.auto_attach(&self.known.clone());
                        }
                    }
                }
                json!({})
            }
            "Target.getTargets" => json!({"targetInfos": self.known.iter().map(|k| self.info(k, "page")).collect::<Vec<_>>()}),
            "Target.getTargetInfo" => match &page {
                Some(k) => json!({"targetInfo": self.info(k, "page")}),
                None if wanted.is_none() => json!({"targetInfo": {"targetId": "browser", "type": "browser", "title": "", "url": "", "attached": true, "canAccessOpener": false}}),
                None => bail!("No target with given id found"),
            },
            "Target.attachToTarget" => {
                let kind = if p["targetId"].as_str().is_some_and(|t| t.starts_with("tab-")) { "tab" } else { "page" };
                json!({"sessionId": self.attach_told(&found()?, kind, sess)?})
            }
            "Target.attachToBrowserTarget" => {
                self.sessions += 1;
                self.browsers.push(format!("session-{}", self.sessions));
                json!({"sessionId": self.browsers.last()})
            }
            "Target.detachFromTarget" => {
                let s = p["sessionId"].as_str().unwrap_or(sess);
                self.browsers.retain(|b| b != s);
                self.tabs.iter_mut().for_each(|t| t.sessions.retain(|x| x.id != s));
                self.tabs.retain(|t| !t.sessions.is_empty());
                json!({})
            }
            "Target.createTarget" => {
                let url = p["url"].as_str().filter(|u| !u.is_empty()).unwrap_or("about:blank");
                // a page opens a tab itself (about:blank too); with none open, the device opens the address
                let opened = match self.known.iter().any(|k| k.app_name == "Safari").then(|| self.any_tab()) {
                    Some(Ok(i)) => {
                        let r = self.tabs[i].call("Runtime.evaluate", json!({"expression": format!("!!window.open({})", json!(url)), "returnByValue": true, "emulateUserGesture": true}))?;
                        r["result"]["value"] == true
                    }
                    _ => false,
                };
                if !opened {
                    ensure!(url != "about:blank", "open a page in Safari first: a blank one can only be opened from it");
                    crate::simctl::open_url(&crate::simctl::Dev::of(&self.inst), url)?;
                }
                let new = self.refresh(Some(Duration::from_secs(10))).context("no new page came")?;
                json!({"targetId": target_id(&new)})
            }
            "Target.activateTarget" => {
                let id = target_id(&found()?);
                let i = self.tabs.iter().position(|t| t.id == id).context("not attached to that page")?;
                self.tabs[i].page_command("", "Page.bringToFront", &json!({}))?
            }
            "Target.closeTarget" | "Page.close" => {
                let k = found()?;
                let i = self.tabs.iter().position(|t| t.id == target_id(&k)).context("not attached to that page")?;
                self.tabs[i].call("Runtime.evaluate", json!({"expression": "window.close()", "emulateUserGesture": true}))?;
                for _ in 0..15 {
                    self.refresh(None);
                    if !self.known.iter().any(|x| x.id == k.id) {
                        return Ok(json!({"success": true}));
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                bail!("a page closes only a tab that a page opened: close this one on the device")
            }
            _ => bail!("'{method}' wasn't found"),
        })
    }
}
