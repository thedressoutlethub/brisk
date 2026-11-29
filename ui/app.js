"use strict";
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

const state = { me: null, names: {}, chans: [], current: null, oldest: null, loading: false, done: false, unread: new Set() };

const esc = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

// Slack mrkdwn -> safe HTML. Input is escaped first; only whitelisted tags are produced.
function render(text) {
  let h = esc(text);
  h = h.replace(/&lt;@([UW][A-Z0-9]+)(?:\|[^&]*?)?&gt;/g, (_, id) => `<span class="mention">@${esc(state.names[id] || id)}</span>`);
  h = h.replace(/&lt;#C[A-Z0-9]+\|([^&]+?)&gt;/g, '<span class="mention">#$1</span>');
  h = h.replace(/&lt;(https?:\/\/[^|&]+?)(?:\|([^&]+?))?&gt;/g, (_, u, l) => `<a href="${u}" target="_blank" rel="noopener noreferrer">${l || u}</a>`);
  h = h.replace(/`([^`\n]+)`/g, "<code>$1</code>");
  h = h.replace(/(^|\W)\*([^*\n]+)\*(?=\W|$)/g, "$1<b>$2</b>");
  h = h.replace(/(^|\W)_([^_\n]+)_(?=\W|$)/g, "$1<i>$2</i>");
  return h;
}

function msgEl(m) {
  const d = document.createElement("div");
  d.className = "msg";
  d.dataset.ts = m.ts;
  const t = new Date(parseFloat(m.ts) * 1000).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  const who = esc(state.names[m.user] || m.user || "app");
  d.innerHTML = `<span class="who">${who}</span><span class="ts">${t}</span><div class="body">${render(m.text || "")}</div>`;
  return d;
}

async function showSetup(msg) {
  $("main").hidden = true; $("setup").hidden = false; $("setup-error").textContent = msg || "";
}

async function start() {
  try {
    state.me = await invoke("connect");
  } catch (e) { return showSetup(String(e)); }
  $("setup").hidden = true; $("main").hidden = false;
  $("team").textContent = state.me.team;
  state.names = await invoke("user_names");
  state.chans = await invoke("conversations");
  drawChannels();
}

function drawChannels() {
  const q = $("filter").value.toLowerCase();
  const nav = $("channels"); nav.textContent = "";
  const frag = document.createDocumentFragment();
  let last = null;
  for (const c of state.chans) {
    if (q && !c.label.toLowerCase().includes(q)) continue;
    const sect = c.is_im ? "Direct messages" : "Channels";
    if (sect !== last) { const s = document.createElement("div"); s.className = "sect"; s.textContent = sect; frag.append(s); last = sect; }
    const el = document.createElement("div");
    el.className = "ch" + (c.id === state.current ? " sel" : "") + (state.unread.has(c.id) ? " unread" : "");
    el.textContent = (c.is_im ? "● " : c.is_private ? "🔒 " : "# ") + c.label;
    el.onclick = () => open(c);
    frag.append(el);
  }
  nav.append(frag);
}

async function open(c) {
  state.current = c.id; state.oldest = null; state.done = false; state.unread.delete(c.id);
  $("chan-title").textContent = (c.is_im ? "" : "# ") + c.label;
  $("composer").hidden = false; $("messages").textContent = "";
  drawChannels();
  await loadMore(true);
  $("input").focus();
}

// Pages backwards; keeps scroll position stable when prepending.
async function loadMore(first) {
  if (state.loading || state.done || !state.current) return;
  state.loading = true;
  const ch = state.current, box = $("messages");
  try {
    const page = await invoke("history", { channel: ch, before: state.oldest });
    if (ch !== state.current) return;
    if (!page.length) { state.done = true; return; }
    state.oldest = page[page.length - 1].ts;
    const prevH = box.scrollHeight;
    const frag = document.createDocumentFragment();
    for (const m of page.slice().reverse()) frag.append(msgEl(m));
    box.prepend(frag);
    box.scrollTop = first ? box.scrollHeight : box.scrollTop + (box.scrollHeight - prevH);
  } finally { state.loading = false; }
}

$("messages").addEventListener("scroll", (e) => { if (e.target.scrollTop < 200) loadMore(false); });

$("composer").addEventListener("submit", (e) => e.preventDefault());
$("input").addEventListener("keydown", async (e) => {
  if (e.key !== "Enter" || e.shiftKey) return;
  e.preventDefault();
  const text = e.target.value.trim();
  if (!text || !state.current) return;
  e.target.value = "";
  try { await invoke("send", { channel: state.current, text, threadTs: null }); }
  catch (err) { e.target.value = text; alert("Send failed: " + err); }
});

$("filter").addEventListener("input", drawChannels);
$("filter").addEventListener("keydown", (e) => {
  if (e.key === "Enter") { const c = state.chans.find((c) => c.label.toLowerCase().includes($("filter").value.toLowerCase())); if (c) { $("filter").value = ""; open(c); } }
  if (e.key === "Escape") { $("filter").value = ""; drawChannels(); $("input").focus(); }
});
document.addEventListener("keydown", (e) => { if (e.ctrlKey && e.key === "k") { e.preventDefault(); $("filter").focus(); } });

$("signout").onclick = async () => { await invoke("sign_out"); location.reload(); };

$("setup-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  $("setup-error").textContent = "Checking…";
  try {
    await invoke("save_tokens", { user: $("tok-user").value, app: $("tok-app").value });
    $("tok-user").value = $("tok-app").value = "";
    start();
  } catch (err) { $("setup-error").textContent = String(err); }
});

listen("slack-event", ({ payload: ev }) => {
  if (ev.type !== "message" || ev.subtype) return;
  if (ev.channel === state.current) {
    const box = $("messages");
    const atBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 80;
    box.append(msgEl(ev));
    if (atBottom) box.scrollTop = box.scrollHeight;
  } else if (ev.user !== state.me?.user_id) {
    state.unread.add(ev.channel); drawChannels();
  }
});

invoke("has_tokens").then((ok) => (ok ? start() : showSetup()));
