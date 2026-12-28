// The page a browser test drives: a window of its own, always drawn and focused. The browser's first page may be the
// browser's own (it can't open windows), and a tab behind another is throttled.
import { readFileSync } from "node:fs";
import { join } from "node:path";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const connect = async (url) => {
  const ws = new WebSocket(url);
  await new Promise((r, no) => { ws.onopen = r; ws.onerror = no; });
  return ws;
};

const call = (ws, method, params) => new Promise((r) => {
  const id = -1 - Math.floor(Math.random() * 1e6);
  const on = (m) => { const j = JSON.parse(m.data); if (j.id === id) { ws.removeEventListener("message", on); r(j.result); } };
  ws.addEventListener("message", on);
  ws.send(JSON.stringify({ id, method, params }));
});

/// The DevTools socket of a new window in the browser started with this profile dir; null: it did not start in 10 s
export async function openPage(profile) {
  for (let i = 0; i < 100; i++) {
    await sleep(100);
    try {
      const [port, path] = readFileSync(join(profile, "DevToolsActivePort"), "utf8").trim().split("\n");
      const browser = await connect(`ws://127.0.0.1:${port}${path}`);
      const { targetId } = await call(browser, "Target.createTarget", { url: "about:blank", newWindow: true });
      browser.close();
      const page = await connect(`ws://127.0.0.1:${port}/devtools/page/${targetId}`);
      await call(page, "Emulation.setFocusEmulationEnabled", { enabled: true });
      // a page nobody watches may stop being drawn: a tiny screencast keeps it going
      await call(page, "Page.startScreencast", { format: "jpeg", quality: 1, maxWidth: 16, maxHeight: 16, everyNthFrame: 60 });
      return page;
    } catch {}
  }
  return null;
}
