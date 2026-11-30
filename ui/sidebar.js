// Sidebar: sections you can organise, unread badges with counts, context menus, resizable panes.
// Slack doesn't expose your sidebar sections to other apps, so the layout lives here (per workspace, in this
// app's own storage) and is removed with everything else when Brisk is uninstalled.

// ---------- helpers app.js relies on ----------
const muteMode = (id) => S.mute[id] || "all";        // all | everything | mentions | muted
const mentionsMe = (text) => !!S.me && (text || "").includes(`<@${S.me.user_id}>`);
const threadUnread = (ch, ts) => S.threads.some((t) => t.channel === ch && t.thread_ts === ts);
const totalUnread = () => S.unread.size + S.threads.length;

// ---------- unread counts ----------
function setUnread(ch, count) {
  if (count > 0) { S.unread.add(ch); S.counts.set(ch, count); }
  else { S.unread.delete(ch); S.counts.delete(ch); S.mentions.delete(ch); }
}
function bumpUnread(ch, mention) {
  S.unread.add(ch);
  S.counts.set(ch, (S.counts.get(ch) || 0) + 1);
  if (mention) S.mentions.set(ch, (S.mentions.get(ch) || 0) + 1);
  drawChannels();
}
function clearUnread(ch) { setUnread(ch, 0); }

// Slack's answer for each conversation (direct messages first), streamed in by the scan.
listen("unread-state", ({ payload: { channel, unread, count } }) => {
  const mode = muteMode(channel);
  if (mode === "muted" || mode === "mentions") return;      // those only badge on live @mentions
  if (channel === S.current) clearUnread(channel); else setUnread(channel, count ?? (unread ? 1 : 0));
  drawChannels();
});
let scanWarned = false;
listen("unread-scan-done", ({ payload }) => {
  S.scan = payload;
  if (payload?.error && !scanWarned) {
    scanWarned = true;
    const e = String(payload.error);
    toast(/missing_scope|not_allowed/.test(e) ? "Slack didn't allow reading unread counts (a permission is missing). Re-create the Slack app from slack/manifest.yaml, or add the channels:read / groups:read / im:read / mpim:read scopes."
      : "Couldn't read unread counts from Slack: " + e, 12000);
  }
});

// ---------- activity (for "recent" sorting) ----------
let activeTimer;
function noteActive(ch, ts) {
  const t = parseFloat(ts);
  if (!t || t <= (S.active[ch] || 0)) return;
  S.active[ch] = t;
  clearTimeout(activeTimer);
  activeTimer = setTimeout(() => { try { localStorage.setItem(`brisk.active.v1.${S.me?.team || ""}`, JSON.stringify(S.active)); } catch {} }, 2000);
  if (L.sort !== "alpha") drawChannels();
}

// ---------- layout (sections, order, hidden, sort) ----------
const defaultLayout = () => ({ order: ["channels", "dms"], sections: {}, hidden: [], collapsed: { hidden: true }, sort: "alpha", unreadOnly: false });
let L = defaultLayout();
const layoutKey = () => `brisk.sidebar.v1.${S.me?.team || ""}`;
function loadLayout() {
  try { L = { ...defaultLayout(), ...(JSON.parse(localStorage.getItem(layoutKey())) || {}) }; } catch { L = defaultLayout(); }
  try { S.active = JSON.parse(localStorage.getItem(`brisk.active.v1.${S.me?.team || ""}`)) || {}; } catch { S.active = {}; }
  // repair: valid keys only, built-in sections present once, every user section listed
  L.order = L.order.filter((k, i, a) => (k === "channels" || k === "dms" || L.sections[k]) && a.indexOf(k) === i);
  for (const k of ["channels", "dms"]) if (!L.order.includes(k)) L.order.push(k);
  for (const k of Object.keys(L.sections)) if (!L.order.includes(k)) L.order.unshift(k);
}
function saveLayout() { try { localStorage.setItem(layoutKey(), JSON.stringify(L)); } catch {} }
const sectionOf = (id) => Object.keys(L.sections).find((k) => L.sections[k].ids.includes(id));
const isHidden = (id) => L.hidden.includes(id);

function detach(id) {
  for (const sec of Object.values(L.sections)) sec.ids = sec.ids.filter((x) => x !== id);
  L.hidden = L.hidden.filter((x) => x !== id);
}
// Put a conversation somewhere: a user section (before `beforeId`), "hidden", or back to its built-in section.
function moveChannel(id, key, beforeId) {
  detach(id);
  if (key === "hidden") L.hidden.push(id);
  else if (L.sections[key]) {
    const ids = L.sections[key].ids, i = beforeId ? ids.indexOf(beforeId) : -1;
    i >= 0 ? ids.splice(i, 0, id) : ids.push(id);
  }
  saveLayout(); drawChannels();
}
function ensureSection(id, name, atTop) {
  if (!L.sections[id]) { L.sections[id] = { name, ids: [], collapsed: false }; atTop ? L.order.unshift(id) : L.order.splice(Math.max(0, L.order.indexOf("channels")), 0, id); }
  return L.sections[id];
}
function newSection(name = "New section") {
  const id = "s" + Date.now().toString(36);
  ensureSection(id, name, true);
  saveLayout(); drawChannels();
  queueMicrotask(() => renameSection(id));
  return id;
}
function renameSection(id) {
  const sn = $("channels").querySelector(`.sect[data-key="${id}"] .sn`);
  if (!sn) return;
  const input = document.createElement("input");
  input.value = L.sections[id].name; input.maxLength = 40;
  sn.replaceWith(input); input.focus(); input.select();
  let done = false;
  const finish = (save) => { if (done) return; done = true; const v = input.value.trim(); if (save && v) { L.sections[id].name = v; saveLayout(); } drawChannels(); };
  input.onkeydown = (e) => { e.stopPropagation(); if (e.key === "Enter") finish(true); if (e.key === "Escape") finish(false); };
  input.onblur = () => finish(true);
  input.onclick = (e) => e.stopPropagation();
}
function deleteSection(id) {
  delete L.sections[id];
  L.order = L.order.filter((k) => k !== id);
  saveLayout(); drawChannels();
}
function moveSection(from, toKey, before) {
  if (from === toKey) return;
  L.order = L.order.filter((k) => k !== from);
  let i = L.order.indexOf(toKey);
  if (i < 0) i = L.order.length;
  L.order.splice(before ? i : i + 1, 0, from);
  saveLayout(); drawChannels();
}
const pin = (id) => { ensureSection("pinned", "Pinned", true); moveChannel(id, "pinned"); };

// ---------- rendering ----------
const labelCmp = (a, b) => a.label.localeCompare(b.label, undefined, { sensitivity: "base", numeric: true });
function sorted(list) {
  return list.slice().sort((a, b) => {
    if (L.sort === "unread") { const d = Number(S.unread.has(b.id)) - Number(S.unread.has(a.id)); if (d) return d; }
    if (L.sort === "recent") { const d = (S.active[b.id] || 0) - (S.active[a.id] || 0); if (d) return d; }
    return labelCmp(a, b);
  });
}

function smallAvatar(c) {
  const d = document.createElement("span");
  d.className = "av"; d.style.setProperty("--h", hueOf(c.user || c.id));
  d.style.cssText += ";width:20px;height:20px;border-radius:5px;display:grid;place-items:center;font-size:11px;font-weight:700;color:#fff;background:hsl(var(--h) 45% 42%);overflow:hidden;position:relative";
  d.textContent = (c.label.trim()[0] || "?").toUpperCase();
  const url = S.avatars[c.user];
  if (url) { const i = new Image(); i.alt = ""; i.loading = "lazy"; i.src = url; i.style.cssText = "position:absolute;inset:0;width:100%;height:100%;object-fit:cover"; i.onerror = () => i.remove(); d.append(i); }
  return d;
}

function badgeEl(c) {
  const b = document.createElement("span");
  const n = S.counts.get(c.id);
  b.className = "badge" + (c.is_dm || S.mentions.get(c.id) > 0 ? " hot" : "") + (n ? "" : " dot");
  if (n) b.textContent = n > 99 ? "99+" : String(n);
  return b;
}

function rowEl(c, key) {
  const el = document.createElement("div"), mode = muteMode(c.id), unread = S.unread.has(c.id) && mode !== "muted";
  el.className = "ch" + (c.id === S.current ? " sel" : "") + (mode === "muted" ? " muted" : mode === "mentions" ? " mentions" : "") + (unread ? " unread" : "");
  el.draggable = true; el.dataset.id = c.id; el.dataset.sec = key;
  const pre = document.createElement("span");
  pre.className = "pre";
  if (c.is_dm) { pre.append(smallAvatar(c)); const d = presenceDot(c); if (d) pre.append(d); }
  else if (c.is_private) pre.innerHTML = ico("lock", 13); else pre.textContent = "#";
  const cl = document.createElement("span");
  cl.className = "cl"; cl.textContent = c.label;
  el.append(pre, cl);
  const st = c.is_dm && S.status[c.user];
  if (st) { const s = document.createElement("span"); s.className = "st"; s.title = st.text || ""; s.innerHTML = statusEmoji(st.emoji); if (s.innerHTML) el.append(s); }
  const mark = { muted: "bell-off", everything: "bell-ring" }[mode];
  if (mark || mode === "mentions") { const m = document.createElement("span"); m.className = "mark"; m.innerHTML = mode === "mentions" ? ico("at", 13) : ico(mark, 13); m.title = MODE_LABEL[mode]; el.append(m); }
  if (unread) el.append(badgeEl(c));
  el.onclick = () => open(c);
  el.oncontextmenu = (e) => { e.preventDefault(); showChannelMenu(e.clientX, e.clientY, c); };
  return el;
}

function groupEl(key, name, rows, { user = false, collapsed = false, q = "" } = {}) {
  const g = document.createElement("div");
  g.className = "group"; g.dataset.key = key;
  const h = document.createElement("div");
  h.className = "sect"; h.dataset.key = key; h.draggable = key !== "hidden";
  const total = rows.reduce((n, c) => n + (S.unread.has(c.id) && muteMode(c.id) !== "muted" ? S.counts.get(c.id) || 1 : 0), 0);
  h.innerHTML = `${ico(collapsed ? "chevron-right" : "chevron-down", 12)}<span class="sn">${esc(name)}</span>`;
  if (collapsed && total) h.append(Object.assign(document.createElement("span"), { className: "badge", textContent: total > 99 ? "99+" : String(total) }));
  h.onclick = () => { toggleCollapsed(key); };
  h.oncontextmenu = (e) => { e.preventDefault(); showSectionMenu(e.clientX, e.clientY, key); };
  g.append(h);
  if (!collapsed) {
    for (const c of rows) g.append(rowEl(c, key));
    if (!rows.length && user && !q) { const e = document.createElement("div"); e.className = "empty-sec"; e.textContent = "Drag conversations here"; g.append(e); }
  }
  return g;
}
function toggleCollapsed(key) {
  if (L.sections[key]) L.sections[key].collapsed = !L.sections[key].collapsed;
  else L.collapsed[key] = !(key === "hidden" ? L.collapsed.hidden !== false : L.collapsed[key]);
  saveLayout(); drawChannels();
}

let drawQueued = false;
function drawChannels() {                       // coalesce bursts of events into one redraw
  if (S.drag) { S.redraw = true; return; }
  if (drawQueued) return;
  drawQueued = true;
  queueMicrotask(() => { drawQueued = false; renderSidebar(); });
}

function renderSidebar() {
  const q = $("filter").value.trim().toLowerCase(), nav = $("channels"), keep = nav.scrollTop;
  nav.textContent = "";
  const frag = document.createDocumentFragment(), byId = new Map(S.chans.map((c) => [c.id, c]));
  const shows = (c) => (!q || c.label.toLowerCase().includes(q)) && (!L.unreadOnly || S.unread.has(c.id) || c.id === S.current);

  // threads with new replies (local to Brisk)
  const th = S.threads.filter((t) => !q || t.snippet.toLowerCase().includes(q)).sort((a, b) => (a.last_ts < b.last_ts ? 1 : -1));
  if (th.length) {
    const g = document.createElement("div"); g.className = "group"; g.dataset.key = "threads";
    g.innerHTML = `<div class="sect"><span class="sn">Threads</span></div>`;
    for (const t of th) {
      const c = byId.get(t.channel), el = document.createElement("div");
      el.className = "ch thread unread";
      el.innerHTML = `<span class="pre">${ico("thread", 13)}</span><span class="cl"></span>`;
      el.querySelector(".cl").textContent = `${c ? (c.is_dm ? c.label : "#" + c.label) : ""} · ${t.snippet}`;
      el.title = t.snippet;
      if (t.count > 0) el.append(Object.assign(document.createElement("span"), { className: "badge hot", textContent: String(t.count) }));
      el.onclick = () => jumpTo(t.channel, t.thread_ts);
      g.append(el);
    }
    frag.append(g);
  }

  const placed = new Set(Object.values(L.sections).flatMap((s) => s.ids)), hidden = new Set(L.hidden);
  for (const key of L.order) {
    let rows, name, user = false, collapsed;
    if (key === "channels" || key === "dms") {
      const dm = key === "dms";
      rows = sorted(S.chans.filter((c) => c.is_dm === dm && !placed.has(c.id) && !hidden.has(c.id)));
      name = dm ? "Direct messages" : "Channels"; collapsed = !!L.collapsed[key];
    } else {
      const sec = L.sections[key];
      rows = sec.ids.map((id) => byId.get(id)).filter(Boolean); name = sec.name; user = true; collapsed = !!sec.collapsed;
    }
    rows = rows.filter(shows);
    if (q || L.unreadOnly) { if (!rows.length) continue; collapsed = false; }
    frag.append(groupEl(key, name, rows, { user, collapsed, q }));
  }
  const hiddenRows = [...hidden].map((id) => byId.get(id)).filter(Boolean).filter(shows);
  if (hiddenRows.length) frag.append(groupEl("hidden", `Hidden (${hiddenRows.length})`, hiddenRows, { collapsed: !q && L.collapsed.hidden !== false }));

  if (!frag.childNodes.length) { const e = document.createElement("div"); e.className = "empty-sec"; e.textContent = L.unreadOnly ? "No unread conversations" : q ? "No matches" : "Nothing here yet"; frag.append(e); }
  nav.append(frag);
  nav.scrollTop = keep;

  const n = totalUnread();
  document.title = n ? `(${n}) Brisk` : "Brisk";
  if (n !== S.lastUnreadCount) { S.lastUnreadCount = n; invoke("set_unread", { count: n }).catch(() => {}); }
  $("org-btn").classList.toggle("on", L.unreadOnly || L.sort !== "alpha");
  trackPresence();
}

// ---------- presence: who is online (people you have a direct message with) ----------
// Slack's live presence feed isn't available to apps connected like Brisk, so the backend asks for each person
// every few minutes, only while the window is visible. Unknown = no dot (never guessed); active = green; away = hollow.
// A status emoji as HTML, or "" if we don't know that emoji (better nothing than a raw ":name:").
const statusEmoji = (e) => { const h = e ? emojiHtml(String(e).replace(/^:|:$/g, "")) : ""; return h.startsWith(":") ? "" : h; };
const hasPresence = (c) => S.presenceOn && c?.is_dm && c.user && !c.bot && Object.hasOwn(S.presence, c.user);
function presenceDot(c) {
  if (!hasPresence(c)) return null;
  const on = S.presence[c.user], i = document.createElement("i");
  i.className = "pd " + (on ? "on" : "off"); i.title = on ? "Active" : "Away";
  return i;
}
function drawChanPresence() {
  const c = S.chans.find((x) => x.id === S.current), box = $("chan-presence");
  box.textContent = "";
  if (!c?.is_dm || !c.user || c.bot) return;
  const bits = [], st = S.status[c.user];
  if (hasPresence(c)) bits.push(`<span class="pd inline ${S.presence[c.user] ? "on" : "off"}"></span>${S.presence[c.user] ? "Active" : "Away"}`);
  if (st && (st.emoji || st.text)) bits.push(`${statusEmoji(st.emoji)} ${esc(st.text || "")}`.trim());
  box.innerHTML = bits.join(' <span class="dotsep">·</span> ');
}
let lastTracked = "", trackTimer;
const resetPresenceTracking = () => { lastTracked = ""; trackPresence(); };
function trackPresence() {                         // tell the backend who the sidebar shows, in order (debounced)
  if (!S.presenceOn) return;
  clearTimeout(trackTimer);
  trackTimer = setTimeout(async () => {
    const ids = [...document.querySelectorAll("#channels .ch[data-id]")].map((r) => S.chans.find((c) => c.id === r.dataset.id)).filter((c) => c?.is_dm && c.user && !c.bot).map((c) => c.user);
    const key = ids.join(",");
    if (key === lastTracked) return;
    lastTracked = key;
    const known = await invoke("track_presence", { ids }).catch(() => null);
    if (known && Object.keys(known).length) { Object.assign(S.presence, known); drawChannels(); drawChanPresence(); }
  }, 800);
}
listen("presence-state", ({ payload: { user, active } }) => { S.presence[user] = active; drawChannels(); drawChanPresence(); });

// ---------- drag and drop (rows between sections, sections in order) ----------
const dropTargets = () => $("channels").querySelectorAll(".drop-before,.drop-after,.drop-into");
function clearDrop() { dropTargets().forEach((e) => e.classList.remove("drop-before", "drop-after", "drop-into")); }
function endDrag() { document.querySelectorAll(".dragging").forEach((e) => e.classList.remove("dragging")); clearDrop(); S.drag = null; S.dropAt = null; if (S.redraw) { S.redraw = false; drawChannels(); } }

function initDnD() {
  const nav = $("channels");
  nav.addEventListener("dragstart", (e) => {
    const row = e.target.closest?.(".ch[data-id]"), head = e.target.closest?.(".sect[data-key]");
    if (row) S.drag = { kind: "chan", id: row.dataset.id };
    else if (head && head.dataset.key !== "hidden") S.drag = { kind: "sec", key: head.dataset.key };
    else return e.preventDefault();
    e.dataTransfer.effectAllowed = "move"; e.dataTransfer.setData("text/plain", row?.dataset.id || head.dataset.key);
    (row || head).classList.add("dragging");
  });
  nav.addEventListener("dragover", (e) => {
    const d = S.drag, g = e.target.closest?.(".group[data-key]");
    if (!d || !g || g.dataset.key === "threads") return;
    e.preventDefault(); e.dataTransfer.dropEffect = "move";
    clearDrop();
    const key = g.dataset.key;
    if (d.kind === "chan") {
      S.dropAt = { key, beforeId: null };
      if (L.sections[key]) {                                    // inside a user section: choose a position
        const rows = [...g.querySelectorAll(".ch[data-id]")].filter((r) => r.dataset.id !== d.id);
        const before = rows.find((r) => { const b = r.getBoundingClientRect(); return e.clientY < b.top + b.height / 2; });
        if (before) { before.classList.add("drop-before"); S.dropAt.beforeId = before.dataset.id; }
        else if (rows.length) rows[rows.length - 1].classList.add("drop-after");
        else g.classList.add("drop-into");
      } else g.classList.add("drop-into");                     // built-in/hidden: dropping returns it there
    } else if (key !== "hidden" && key !== d.key) {
      const b = g.getBoundingClientRect(), before = e.clientY < b.top + b.height / 2;
      S.dropAt = { key, before };
      g.querySelector(".sect")?.classList.add(before ? "drop-before" : "drop-after");
    }
  });
  nav.addEventListener("drop", (e) => {
    e.preventDefault();
    const d = S.drag, t = S.dropAt;
    if (d && t) d.kind === "chan" ? moveChannel(d.id, t.key, t.beforeId) : moveSection(d.key, t.key, t.before);
    endDrag();
  });
  nav.addEventListener("dragend", endDrag);
  nav.addEventListener("dragleave", (e) => { if (!nav.contains(e.relatedTarget)) clearDrop(); });
}

// ---------- menus ----------
const MODE_LABEL = { all: "Default (badge, notify for @you)", everything: "Every message", mentions: "Mentions only", muted: "Mute" };
const hideCtx = () => { $("ctx").hidden = true; };
function showMenu(x, y, items) {
  const m = $("ctx");
  m.textContent = "";
  for (const it of items) {
    if (it.sep) { m.append(Object.assign(document.createElement("div"), { className: "sep" })); continue; }
    const b = document.createElement("button");
    b.type = "button"; b.disabled = !!it.disabled;
    b.innerHTML = `<span class="tick">${it.checked ? ico("check", 14) : ""}</span><span>${esc(it.label)}</span>`;
    b.onclick = () => { hideCtx(); it.fn?.(); };
    m.append(b);
  }
  m.hidden = false;
  m.style.left = m.style.top = "0px";
  const w = m.offsetWidth, h = m.offsetHeight;
  m.style.left = Math.max(8, Math.min(x, innerWidth - w - 8)) + "px";
  m.style.top = Math.max(8, Math.min(y, innerHeight - h - 8)) + "px";
}
document.addEventListener("mousedown", (e) => { if (!e.target.closest("#ctx")) hideCtx(); });
document.addEventListener("keydown", (e) => { if (e.key === "Escape") hideCtx(); });
window.addEventListener("blur", hideCtx);

function showChannelMenu(x, y, c) {
  const cur = muteMode(c.id), sec = sectionOf(c.id), items = [];
  for (const mode of c.is_dm ? ["all", "muted"] : ["all", "everything", "mentions", "muted"]) items.push({ label: MODE_LABEL[mode], checked: mode === cur, fn: () => setMute(c, mode) });
  items.push({ sep: true });
  items.push(sec === "pinned" ? { label: "Unpin", fn: () => moveChannel(c.id) } : { label: "Pin to top", fn: () => pin(c.id) });
  for (const k of L.order) if (L.sections[k] && k !== sec && k !== "pinned") items.push({ label: `Move to “${L.sections[k].name}”`, fn: () => moveChannel(c.id, k) });
  items.push({ label: "Move to a new section…", fn: () => { const id = newSection(); moveChannel(c.id, id); } });
  if (sec) items.push({ label: "Back to the default list", fn: () => moveChannel(c.id) });
  items.push({ sep: true });
  items.push(isHidden(c.id) ? { label: "Show in the sidebar", fn: () => moveChannel(c.id) } : { label: "Hide from the sidebar", fn: () => moveChannel(c.id, "hidden") });
  showMenu(x, y, items);
}

function showSectionMenu(x, y, key) {
  const user = !!L.sections[key], collapsed = user ? L.sections[key].collapsed : key === "hidden" ? L.collapsed.hidden !== false : !!L.collapsed[key];
  const items = [{ label: collapsed ? "Expand" : "Collapse", fn: () => toggleCollapsed(key) }];
  if (user) items.push({ label: "Rename", fn: () => renameSection(key) }, { label: "Delete section (keeps the conversations)", fn: () => deleteSection(key) });
  items.push({ sep: true }, { label: "New section", fn: () => newSection() });
  showMenu(x, y, items);
}

async function setMute(c, mode) {
  if (muteMode(c.id) === mode) return;
  try { await invoke("set_channel_mute", { channel: c.id, mode }); }
  catch (e) { return toast("Couldn't save that setting: " + e); }
  mode === "all" ? delete S.mute[c.id] : (S.mute[c.id] = mode);
  if (mode === "muted" || mode === "mentions") clearUnread(c.id);   // what showed before may not have been a mention
  drawChannels(); drawChanMute();
  toast(`${c.is_dm ? "" : "#"}${c.label}: ${MODE_LABEL[mode].toLowerCase()}`);
  if (mode === "all" || mode === "everything") syncUnread(true);   // it may have unread messages we ignored
}

function drawChanMute() {
  const c = S.chans.find((x) => x.id === S.current), b = $("chan-mute");
  b.hidden = !c;
  if (!c) return;
  const mode = muteMode(c.id);
  b.innerHTML = ico({ all: "bell", everything: "bell-ring", mentions: "at", muted: "bell-off" }[mode], 17);
  b.title = "Notifications: " + MODE_LABEL[mode] + " (click to change)";
  b.onclick = () => { const r = b.getBoundingClientRect(); showChannelMenu(r.right - 220, r.bottom + 4, c); };
}

// ---------- organize: sort, unread-only, sections, auto-organize, starred ----------
const setSort = (s) => { L.sort = s; saveLayout(); drawChannels(); };
$("org-btn").onclick = () => {
  const r = $("org-btn").getBoundingClientRect();
  showMenu(r.left, r.bottom + 4, [
    { label: "Sort A to Z", checked: L.sort === "alpha", fn: () => setSort("alpha") },
    { label: "Sort by recent activity", checked: L.sort === "recent", fn: () => setSort("recent") },
    { label: "Unread first", checked: L.sort === "unread", fn: () => setSort("unread") },
    { sep: true },
    { label: "Show only unread", checked: L.unreadOnly, fn: () => { L.unreadOnly = !L.unreadOnly; saveLayout(); drawChannels(); } },
    { sep: true },
    { label: "New section", fn: () => newSection() },
    { label: "Auto-organize and import…", fn: openOrganize },
    { label: "Reset the sidebar layout", fn: resetLayout },
  ]);
};
function resetLayout() {
  const before = JSON.stringify(L);
  L = defaultLayout(); saveLayout(); drawChannels();
  toast("Sidebar layout reset", 8000, { label: "Undo", fn: () => { L = JSON.parse(before); saveLayout(); drawChannels(); } });
}

// Channels that share a name prefix (proj-banners, proj-preorder, ...) make a natural section.
function suggestGroups() {
  const placed = new Set(Object.values(L.sections).flatMap((s) => s.ids)), groups = new Map();
  for (const c of S.chans) {
    if (c.is_dm || placed.has(c.id) || isHidden(c.id)) continue;
    const m = c.label.match(/^([a-z0-9]{2,})[-_]/i);
    if (m) { const k = m[1].toLowerCase(); (groups.get(k) || groups.set(k, []).get(k)).push(c); }
  }
  return [...groups].filter(([, l]) => l.length >= 3).sort((a, b) => b[1].length - a[1].length || a[0].localeCompare(b[0]))
    .map(([k, list]) => ({ key: k, name: k[0].toUpperCase() + k.slice(1), list }));
}
function openOrganize() {
  const box = $("org-suggest"), found = suggestGroups();
  box.textContent = ""; $("org-note").textContent = "";
  if (!found.length) box.innerHTML = '<p class="hint">No groups of 3 or more channels share a name prefix.</p>';
  for (const g of found) {
    const lab = document.createElement("label");
    lab.className = "check";
    lab.innerHTML = `<input type="checkbox" checked data-key="${esc(g.key)}"> <span>${esc(g.name)}</span><small>${g.list.length} channels: ${esc(g.list.slice(0, 3).map((c) => c.label).join(", "))}…</small>`;
    box.append(lab);
  }
  $("org-apply").disabled = !found.length;
  $("org-apply").onclick = () => {
    const before = JSON.stringify(L), keys = [...box.querySelectorAll("input:checked")].map((i) => i.dataset.key);
    for (const g of found.filter((x) => keys.includes(x.key))) {
      const id = "g-" + g.key, sec = ensureSection(id, g.name, false);
      for (const c of g.list) { detach(c.id); sec.ids.push(c.id); }
      sec.ids.sort((a, b) => labelCmp(byLabel(a), byLabel(b)));
    }
    saveLayout(); drawChannels(); $("organize").close();
    toast(`Created ${keys.length} section${keys.length === 1 ? "" : "s"}. Drag things around to taste.`, 10000, { label: "Undo", fn: () => { L = JSON.parse(before); saveLayout(); drawChannels(); } });
  };
  $("org-starred").onclick = importStarred;
  $("organize").showModal();
}
const byLabel = (id) => S.chans.find((c) => c.id === id) || { label: "" };

async function importStarred() {
  const note = $("org-note");
  note.textContent = "Asking Slack…";
  try {
    const known = new Set(S.chans.map((c) => c.id)), ids = ((await invoke("starred")) || []).filter((id) => known.has(id));
    if (!ids.length) { note.textContent = "None of your conversations are starred in Slack. (Slack replaced starring with sidebar sections, which apps can't read, so only conversations you starred long ago would show up here.)"; return; }
    const before = JSON.stringify(L), sec = ensureSection("starred", "Starred", true);
    for (const id of ids) if (!sec.ids.includes(id)) { detach(id); sec.ids.push(id); }
    saveLayout(); drawChannels(); $("organize").close();
    toast(`Imported ${ids.length} starred conversation${ids.length === 1 ? "" : "s"}`, 10000, { label: "Undo", fn: () => { L = JSON.parse(before); saveLayout(); drawChannels(); } });
  } catch (e) {
    note.textContent = /missing_scope|not_allowed/.test(String(e)) ? "Slack didn't allow reading your stars (the stars:read permission is missing)." : "Couldn't import: " + e;
  }
}

// ---------- keyboard: Alt+Up / Alt+Down moves through the list as you see it ----------
document.addEventListener("keydown", (e) => {
  if (!e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
  const rows = [...$("channels").querySelectorAll(".ch[data-id]")].filter((r) => !r.closest(".group[data-key='hidden']") || $("filter").value);
  if (!rows.length) return;
  e.preventDefault();
  const i = rows.findIndex((r) => r.dataset.id === S.current), next = rows[Math.max(0, Math.min(rows.length - 1, i + (e.key === "ArrowDown" ? 1 : -1)))];
  next?.click(); next?.scrollIntoView({ block: "nearest" });
});

// ---------- drag the edges to resize the sidebar and the thread panel ----------
function initSplitters() {
  const root = document.documentElement;
  for (const [id, cssVar, min, max, dir, def, key] of [["split-side", "--side-w", 180, 480, 1, 260, "brisk.sideW"], ["split-thread", "--thread-w", 280, 760, -1, 380, "brisk.threadW"]]) {
    const el = $(id), width = () => parseFloat(getComputedStyle(root).getPropertyValue(cssVar)) || def;
    try { const saved = Number(localStorage.getItem(key)); if (saved) root.style.setProperty(cssVar, Math.min(max, Math.max(min, saved)) + "px"); } catch {}
    el.addEventListener("pointerdown", (e) => {
      e.preventDefault(); el.setPointerCapture(e.pointerId);
      const x0 = e.clientX, w0 = width();
      document.body.classList.add("resizing"); el.classList.add("on");
      const move = (ev) => root.style.setProperty(cssVar, Math.min(max, Math.max(min, w0 + dir * (ev.clientX - x0))) + "px");
      const up = () => {
        el.removeEventListener("pointermove", move); el.removeEventListener("pointerup", up);
        document.body.classList.remove("resizing"); el.classList.remove("on");
        try { localStorage.setItem(key, String(Math.round(width()))); } catch {}
      };
      el.addEventListener("pointermove", move); el.addEventListener("pointerup", up);
    });
    el.addEventListener("dblclick", () => { root.style.setProperty(cssVar, def + "px"); try { localStorage.removeItem(key); } catch {} });
  }
}
initDnD();
