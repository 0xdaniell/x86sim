// x86sim inspect --cdp on a running phone, over the plain protocol (no package needed):
//   node tests/web/cdp.mjs PHONE        (X86SIM_BIN: the binary to test, default x86sim)
// It serves two small pages itself and uses a tab of its own in the phone's Safari.
import { spawn, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { createInterface } from "node:readline";

const phone = process.argv[2], bin = process.env.X86SIM_BIN ?? "x86sim";
if (!phone) { console.error("usage: node tests/web/cdp.mjs PHONE"); process.exit(2); }
const pages = {
  "/one": `<title>One</title><button id=b onclick="o.textContent='clicked '+event.detail">Press</button><p id=o></p>
    <form onsubmit="event.preventDefault();o.textContent=q.value"><label>Name <input id=q></label></form><a href="/two">Two</a>
    <script>console.log("hello", 1)</script>`,
  "/two": `<title>Two</title><h1>Second</h1><iframe id=f src="/one"></iframe>`,
};
const site = createServer((q, r) => { r.setHeader("content-type", "text/html"); r.statusCode = pages[q.url] ? 200 : 404; r.end("<!doctype html><meta name=viewport content='width=device-width'>" + (pages[q.url] ?? "")); });
await new Promise((r) => site.listen(0, "127.0.0.1", r));
const base = `http://127.0.0.1:${site.address().port}`;

let failed = 0;
const ok = (name, good, got = "") => { if (!good) failed++; console.log(good ? "  ok  " : "  FAIL", name, good ? "" : JSON.stringify(got)); };
const until = async (f, ms = 8000) => { for (const end = Date.now() + ms; Date.now() < end; await new Promise((r) => setTimeout(r, 50))) { const v = await f(); if (v) return v; } };

const bridge = spawn(bin, ["inspect", phone, "--cdp=0"], { stdio: ["ignore", "pipe", "inherit"] });
let ws;
try {
  const url = await new Promise((res, rej) => { createInterface({ input: bridge.stdout }).once("line", res); bridge.once("exit", () => rej(new Error("the bridge ended"))); setTimeout(() => rej(new Error("no address in 40 s")), 40000); });
  const get = async (path, headers) => (await fetch(url + path, { headers }));
  ok("a web page is refused", (await get("/json/list", { origin: "https://example.com" })).status === 403);
  ok("version", /^Safari\//.test((await (await get("/json/version")).json()).Browser));
  const { webSocketDebuggerUrl } = await (await get("/json/version")).json();
  ws = new WebSocket(webSocketDebuggerUrl);
  const answers = new Map(), events = []; let n = 0, sessionId;
  ws.onmessage = ({ data }) => { const m = JSON.parse(data); m.id ? answers.get(m.id)(m) : events.push(m); };
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(new Error("no socket")); });
  const raw = (method, params = {}) => new Promise((res) => { answers.set(++n, res); ws.send(JSON.stringify({ id: n, method, params, sessionId })); });
  const send = async (method, params) => { const m = await raw(method, params); if (m.error) throw new Error(`${method}: ${m.error.message}`); return m.result; };
  const js = async (expression) => (await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result;
  const seen = (method, of = () => true) => until(() => events.find((e) => e.method === method && of(e.params)));

  if (!(await send("Target.getTargets")).targetInfos.length) {
    spawnSync(bin, ["--phone", phone, "openurl", base + "/two"], { stdio: "inherit" });
    await until(async () => (await send("Target.getTargets")).targetInfos.length);
  }
  const target = { id: (await send("Target.createTarget", { url: base + "/one" })).targetId };
  ok("a new tab", await until(async () => (await (await get("/json/list")).json()).find((t) => t.id === target.id && t.url === base + "/one")));

  sessionId = (await send("Target.attachToTarget", { targetId: target.id, flatten: true })).sessionId;
  for (const m of ["Page.enable", "Runtime.enable", "Network.enable"]) await send(m);
  await send("Page.setLifecycleEventsEnabled", { enabled: true });
  events.length = 0;

  const nav = await send("Page.navigate", { url: base + "/one" });
  ok("the main frame's id is the target's", nav.frameId === target.id, nav);
  ok("load", await seen("Page.lifecycleEvent", (p) => p.name === "load" && p.loaderId === nav.loaderId));
  ok("the document's request is its loader", await seen("Network.responseReceived", (p) => p.requestId === nav.loaderId && p.response.status === 200));
  ok("console", await seen("Runtime.consoleAPICalled", (p) => p.args[0].value === "hello" && p.args[1].value === 1));
  ok("a promise's value", (await js("new Promise((r) => setTimeout(() => r({ a: [1] }), 50))")).value?.a?.[0] === 1);
  ok("NaN", (await js("NaN")).unserializableValue === "NaN");
  ok("an exception", (await send("Runtime.evaluate", { expression: "nope()" })).exceptionDetails);
  ok("an unknown command", (await raw("Fetch.enable")).error?.code === -32601);

  const ax = async () => (await send("Accessibility.getFullAXTree")).nodes;
  const button = (await ax()).find((x) => x.role.value === "button");
  ok("accessibility", button?.name.value === "Press" && (await ax()).some((x) => x.role.value === "textbox" && x.name.value === "Name"));
  const [quad] = (await send("DOM.getContentQuads", { backendNodeId: button.backendDOMNodeId })).quads;
  const at = { x: (quad[0] + quad[2]) / 2, y: (quad[1] + quad[5]) / 2, button: "left", clickCount: 1 };
  for (const type of ["mousePressed", "mouseReleased"]) await send("Input.dispatchMouseEvent", { type, ...at });
  ok("click (a node's id lives on)", (await js("o.textContent")).value === "clicked 1");
  await js("q.focus()"); await send("Input.insertText", { text: "Ann" });
  await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", text: "\r" });
  ok("type and Enter", (await js("o.textContent")).value === "Ann");
  const png = Buffer.from((await send("Page.captureScreenshot")).data, "base64");
  ok("screenshot", png.length > 1000 && png.toString("latin1", 1, 4) === "PNG", png.length);

  await js("history.pushState({}, '', '/pushed')");
  ok("pushState", await seen("Page.navigatedWithinDocument", (p) => p.url === base + "/pushed"));
  await send("Page.navigate", { url: base + "/two" });
  ok("iframe", await seen("Page.frameAttached", (p) => p.parentFrameId === target.id) && await seen("Runtime.executionContextCreated", (p) => p.context.auxData.frameId !== target.id));
  await send("Page.navigate", { url: base + "/one" }); await until(async () => (await js("document.readyState")).value === "complete");
  events.length = 0;
  await send("Page.navigateToHistoryEntry", { entryId: -1 });
  ok("back (from the back-forward cache)", await seen("Page.frameNavigated", (p) => p.frame.url === base + "/two") && await seen("Page.loadEventFired") && (await js("document.title")).value === "Two" && await seen("Page.frameAttached"));
  for (const to of [base.replace("127.0.0.1", "localhost"), base]) {
    const { loaderId } = await send("Page.navigate", { url: to + "/one" });
    ok("another site (a new process): " + to, await seen("Network.requestWillBeSent", (p) => p.requestId === loaderId && p.type === "Document"), events.filter((e) => /^Network/.test(e.method)));
  }
  const refused = await send("Page.navigate", { url: "http://127.0.0.1:9/" });
  ok("an address that can't be opened", refused.errorText, refused);
  ok("the tab closes", (await send("Target.closeTarget", { targetId: target.id })).success);
} catch (e) {
  ok(e.message, false);
} finally {
  ws?.close(); bridge.kill(); site.close();
}
console.log(failed ? `cdp: ${failed} failed` : "cdp: all passed");
process.exit(failed ? 1 : 0);
