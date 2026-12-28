// What WebKit's inspector has no command for, done in the page (cdp.rs calls one of these by name)
({
  // the element at a point of the window, in same-origin frames too, and the point in its own frame
  at(x, y) {
    let doc = document, el = doc.elementFromPoint(x, y);
    for (;;) {
      if (el?.shadowRoot?.elementFromPoint(x, y) && el.shadowRoot.elementFromPoint(x, y) !== el) { el = el.shadowRoot.elementFromPoint(x, y); continue; }
      let inner = null;
      try { inner = el?.contentDocument; } catch {}
      if (!inner) return { el: el ?? doc.documentElement, x, y };
      const r = el.getBoundingClientRect();
      x -= r.left + el.clientLeft; y -= r.top + el.clientTop; doc = inner; el = doc.elementFromPoint(x, y);
    }
  },
  mods: (m) => ({ altKey: !!(m & 1), ctrlKey: !!(m & 2), metaKey: !!(m & 4), shiftKey: !!(m & 8) }),
  mouse(type, px, py, button, clicks, dx, dy, m, pointerType) {
    const { el, x, y } = this.at(px, py), w = el.ownerDocument.defaultView, down = Symbol.for("x86sim.down");
    const b = Math.max(0, ["left", "middle", "right"].indexOf(button)), held = type === "mousePressed" ? 1 << b : 0;
    const init = { bubbles: true, cancelable: true, composed: true, view: w, clientX: x, clientY: y, button: type === "mouseMoved" ? 0 : b, buttons: held, detail: clicks, ...this.mods(m) };
    const send = (C, t, more) => el.dispatchEvent(new w[C](t, { ...init, ...more }));
    const pointer = (t) => send("PointerEvent", t, { pointerId: 1, isPrimary: true, pointerType });
    if (type === "mouseWheel") {
      if (!send("WheelEvent", "wheel", { deltaX: dx, deltaY: dy })) return;
      let s = el;
      while (s && !(s.scrollHeight > s.clientHeight && /auto|scroll/.test(w.getComputedStyle(s).overflowY))) s = s.parentElement;
      (s ?? w).scrollBy(dx, dy);
    } else if (type === "mouseMoved") {
      pointer("pointermove"); send("MouseEvent", "mousemove"); send("MouseEvent", "mouseover");
    } else if (type === "mousePressed") {
      globalThis[down] = el;
      pointer("pointerdown");
      if (send("MouseEvent", "mousedown")) {
        const f = el.closest("a[href],button,input,select,textarea,label,[tabindex],[contenteditable]");
        if (f && f.localName !== "label") f.focus({ preventScroll: true });
        else if (!f) el.ownerDocument.activeElement?.blur();
      }
    } else {
      pointer("pointerup"); send("MouseEvent", "mouseup");
      if (globalThis[down] === el && !el.closest(":disabled")) {
        if (b === 2) send("MouseEvent", "contextmenu");
        else if (b === 0) { send("PointerEvent", "click", { pointerId: 1, pointerType }); if (clicks === 2) send("MouseEvent", "dblclick"); }
      }
      globalThis[down] = null;
    }
  },
  // a finger lifts where it was
  lift() { const el = globalThis[Symbol.for("x86sim.down")], r = el?.getClientRects()[0]; if (r) { const [q] = this.quads(el); this.mouse("mouseReleased", (q[0] + q[2]) / 2, (q[1] + q[5]) / 2, "left", 1, 0, 0, 0, "touch"); } },
  active() {
    let el = document.activeElement ?? document.body;
    for (;;) {
      let inner = el.shadowRoot?.activeElement;
      try { inner ??= el.contentDocument?.activeElement; } catch {}
      if (!inner) return el;
      el = inner;
    }
  },
  text(s) {
    const el = this.active();
    if (el.ownerDocument.execCommand("insertText", false, s) || !("value" in el)) return;
    el.setRangeText(s, el.selectionStart, el.selectionEnd, "end");
    el.dispatchEvent(new InputEvent("input", { bubbles: true, data: s, inputType: "insertText" }));
  },
  key(type, key, code, text, m) {
    const el = this.active(), d = el.ownerDocument, ev = (t) => el.dispatchEvent(new KeyboardEvent(t, { key, code, bubbles: true, cancelable: true, composed: true, ...this.mods(m) }));
    if (type === "keyUp") return void ev("keyup");
    if (type !== "char" && !ev("keydown")) return;
    if (m & 6) return void (key.toLowerCase() === "a" && d.execCommand("selectAll"));
    if (type === "rawKeyDown") text = "";
    const button = /^(button|a|summary)$/.test(el.localName) || /^(button|submit|reset|checkbox|radio)$/.test(el.type);
    if (text && !ev("keypress")) return;
    if (key === "Enter" && button || key === " " && button && el.localName !== "a") el.click();
    else if (key === "Enter" && el.localName === "input") el.form?.requestSubmit(el.form.querySelector("[type=submit],button:not([type])"));
    else if (key === "Enter" && text) d.execCommand("insertLineBreak");
    else if (text) this.text(text);
    else if (key === "Backspace") d.execCommand("delete");
    else if (key === "Delete") d.execCommand("forwardDelete");
    else if (key === "Tab") {
      const all = [...d.querySelectorAll("a[href],button,input,select,textarea,[tabindex]")].filter((e) => e.tabIndex >= 0 && !e.disabled && e.getClientRects().length);
      all[(all.indexOf(el) + (m & 8 ? -1 : 1) + all.length) % all.length]?.focus();
    }
  },
  // an element's boxes in the top window
  quads(node) {
    const el = node.nodeType === 1 ? node : node.parentElement;
    let dx = 0, dy = 0;
    for (let w = el.ownerDocument.defaultView; w && w !== w.parent; w = w.parent) {
      let f = null;
      try { f = w.frameElement; } catch {}
      if (!f) break;
      const r = f.getBoundingClientRect(); dx += r.left + f.clientLeft; dy += r.top + f.clientTop;
    }
    return [...el.getClientRects()].filter((r) => r.width && r.height).map((r) => { const l = r.left + dx, t = r.top + dy, R = r.right + dx, b = r.bottom + dy; return [l, t, R, t, R, b, l, b]; });
  },
  scrollTo(node) {
    const el = node.nodeType === 1 ? node : node.parentElement;
    if (!node.isConnected) return "Node is detached from document";
    if (!el.getClientRects().length) return "Node does not have a layout object";
    const r = el.getBoundingClientRect(), w = el.ownerDocument.defaultView;
    if (r.top < 0 || r.left < 0 || r.bottom > w.innerHeight || r.right > w.innerWidth) el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
  },
  node: (n) => ({ nodeType: n.nodeType, nodeName: n.nodeName, localName: n.localName ?? "", nodeValue: n.nodeValue ?? "", childNodeCount: n.childNodes.length, attributes: [...(n.attributes ?? [])].flatMap((a) => [a.name, a.value]) }),
  iframes: () => [...document.querySelectorAll("iframe,frame")],
  // a document's nodes for the accessibility tree, parents first
  tree() {
    const all = [document];
    const walk = (n) => {
      for (const c of (n.shadowRoot ?? n).childNodes) {
        if (c.nodeType === 3 ? !c.data.trim() : c.nodeType !== 1 || /^(head|script|style|noscript|template|meta|link)$/.test(c.localName)) continue;
        all.push(c); walk(c);
      }
    };
    walk(document);
    return all;
  },
  // what WebKit's own properties of these nodes lack: the parent (its place in the list), a text, a field's value
  facts(all) {
    const at = new Map(all.map((n, i) => [n, i])), words = (s) => s.trim().replace(/\s+/g, " ");
    return all.map((n) => {
      if (n.nodeType === 9) return { role: "RootWebArea", name: n.title };
      const f = { parent: at.get(n.parentNode) ?? at.get(n.getRootNode().host) };
      if (n.nodeType === 3) return { ...f, role: "StaticText", name: words(n.data) };
      f.tag = n.localName;
      if (f.tag === "option") Object.assign(f, { role: "option", name: n.label });
      else if (f.tag === "iframe") f.role = "Iframe";
      else if (f.tag === "select") Object.assign(f, { role: "combobox", value: n.selectedOptions[0]?.label });
      else if (f.tag === "textarea" || f.tag === "input" && !/^(checkbox|radio)$/.test(n.type)) f.value = n.type === "password" ? "•".repeat(n.value.length) : n.value;
      return f;
    });
  },
  metrics() {
    const d = document.documentElement, v = visualViewport, css = { pageX: scrollX, pageY: scrollY, clientWidth: d.clientWidth, clientHeight: innerHeight };
    const view = { offsetX: v.offsetLeft, offsetY: v.offsetTop, pageX: v.pageLeft, pageY: v.pageTop, clientWidth: v.width, clientHeight: v.height, scale: v.scale, zoom: 1 };
    const size = { x: 0, y: 0, width: d.scrollWidth, height: Math.max(d.scrollHeight, innerHeight) };
    return { layoutViewport: css, cssLayoutViewport: css, visualViewport: view, cssVisualViewport: view, contentSize: size, cssContentSize: size };
  },
})
