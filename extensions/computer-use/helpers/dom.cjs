// Fixed read-only CDP queries to a browser deliberately started with loopback debugging.
const req = JSON.parse(Buffer.from("__REQUEST__", "base64").toString());
const endpoint = "127.0.0.1:" + req.port;
const clean = s => String(s ?? "").replace(/\s+/g, " ").trim().slice(0, 160);

function describe(root, focused) {
  const rows = [];
  let truncated = false;
  function visit(node, depth) {
    if (rows.length >= 300 || depth >= 32) { truncated = true; return; }
    const tag = node.localName || node.nodeName;
    if (node.nodeType === 10 || node.shadowRootType === "user-agent") return;
    if (["script", "style", "noscript", "template", "head", "#comment"].includes(tag)) return;
    if (node.nodeType === 3) {
      const text = clean(node.nodeValue);
      if (text) rows.push({ depth, text });
      return;
    }
    const item = { depth, tag };
    if (focused && focused === node.nodeId) item.focused = true;
    const attrs = node.attributes ?? [];
    for (let i = 0; i < attrs.length; i += 2) {
      const key = attrs[i];
      if (["id", "role", "aria-label", "type", "placeholder", "alt"].includes(key)) item[key] = clean(attrs[i+1]);
    }
    rows.push(item);
    // Input values can also appear as plain text inside browser shadow DOM.
    if (tag === "input" || tag === "textarea" || attrs.includes("contenteditable")) return;
    for (const child of node.children ?? []) visit(child, depth + 1);
    for (const shadow of node.shadowRoots ?? []) visit(shadow, depth + 1);
    if (node.contentDocument) visit(node.contentDocument, depth + 1);
  }
  visit(root, 0);
  return { nodes: rows, truncated };
}

async function main() {
  if (typeof WebSocket === "undefined") throw Error("DOM inspection requires Node 22.4+");
  const response = await fetch("http://" + endpoint + "/json/list", { redirect: "error" });
  if (!response.ok) throw Error("Browser did not return the page list");
  const pages = (await response.json()).filter(p => p.type === "page" && !/^(chrome|devtools|edge)(-extension)?:/.test(p.url));
  if (req.action === "tabs") {
    return { tabs: pages.slice(0, 100).map(p => ({ id: p.id, title: clean(p.title) })) };
  }
  const page = pages.find(p => p.id === req.tab);
  if (!page || !/^[a-zA-Z0-9-]+$/.test(page.id)) throw Error("Unknown tab ID. Run tabs again.");
  // Never follow WebSocket URLs supplied by a remote response.
  const socket = new WebSocket("ws://" + endpoint + "/devtools/page/" + page.id);
  return new Promise((resolve, reject) => {
    let root;
    socket.onopen = () => socket.send(JSON.stringify({ id: 1, method: "DOM.getDocument", params: { depth: -1, pierce: true } }));
    socket.onerror = () => reject(Error("Browser refused the debugger connection"));
    socket.onclose = () => reject(Error("Browser closed the connection"));
    socket.onmessage = e => {
      try {
        const msg = JSON.parse(e.data);
        if (msg.id === 1) {
          if (msg.error) throw Error(msg.error.message);
          root = msg.result.root;
          socket.send(JSON.stringify({ id: 2, method: "DOM.querySelector", params: { nodeId: root.nodeId, selector: ":focus" } }));
        } else if (msg.id === 2 && root) {
          resolve(describe(root, msg.result?.nodeId));
          socket.close();
        }
      } catch (error) { reject(error); socket.close(); }
    };
  });
}

const timeout = setTimeout(() => { console.error("Browser timed out"); process.exit(1); }, 8000);
main().then(result => console.log(JSON.stringify(result))).catch(error => {
  console.error("Cannot read browser on " + endpoint + ". Use a dedicated Chromium debugging profile. " + error.message);
  process.exitCode = 1;
}).finally(() => clearTimeout(timeout));
