"use strict";
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

const MAX_UPLOAD = 100 * 1024 * 1024;
const S = {
  me: null, names: {}, chans: [], custom: {},
  current: null, oldest: null, loading: false, done: false,
  msgs: new Map(),                 // ts -> message, current channel
  thread: null,                    // { channel, ts, msgs: Map }
  settings: { keywords: [], dnd: { enabled: false, start: "22:00", end: "08:00", days: [0, 1, 2, 3, 4, 5, 6], allow_dms: false, snooze_until: null } },
  dnd: { active: false, snooze_until: null },
  mute: {}, threads: [], unread: new Set(), counts: new Map(), mentions: new Map(), avatars: {}, active: {}, rt: { state: "connecting" }, pill: 0, presence: {}, status: {}, presenceOn: (() => { try { return localStorage.getItem("brisk.presence") !== "0"; } catch { return true; } })(), marked: {}, lastUnreadCount: -1, lastScan: 0,
  muted: localStorage.getItem("muted") === "1",
};

// ---------- emoji ----------
const UNI = {};
"+1 👍 -1 👎 thumbsup 👍 thumbsdown 👎 heart ❤️ blue_heart 💙 green_heart 💚 yellow_heart 💛 purple_heart 💜 broken_heart 💔 two_hearts 💕 joy 😂 smile 😄 grinning 😀 grin 😁 laughing 😆 sweat_smile 😅 wink 😉 blush 😊 slightly_smiling_face 🙂 upside_down_face 🙃 heart_eyes 😍 sunglasses 😎 thinking_face 🤔 relieved 😌 neutral_face 😐 expressionless 😑 roll_eyes 🙄 hugging_face 🤗 zany_face 🤪 partying_face 🥳 face_with_monocle 🧐 nerd_face 🤓 sleeping 😴 mask 😷 sob 😭 cry 😢 disappointed 😞 slightly_frowning_face 🙁 angry 😠 rage 😡 scream 😱 skull 💀 ghost 👻 see_no_evil 🙈 hear_no_evil 🙉 speak_no_evil 🙊 pray 🙏 clap 👏 raised_hands 🙌 ok_hand 👌 wave 👋 muscle 💪 point_up 👆 point_down 👇 point_left 👈 point_right 👉 raised_hand ✋ v ✌️ crossed_fingers 🤞 handshake 🤝 writing_hand ✍️ facepalm 🤦 shrug 🤷 raising_hand 🙋 eyes 👀 brain 🧠 tada 🎉 confetti_ball 🎊 fire 🔥 sparkles ✨ star ⭐ zap ⚡ boom 💥 rocket 🚀 trophy 🏆 medal 🏅 gift 🎁 100 💯 white_check_mark ✅ heavy_check_mark ✔️ x ❌ warning ⚠️ question ❓ exclamation ❗ heavy_plus_sign ➕ heavy_minus_sign ➖ arrow_up ⬆️ arrow_down ⬇️ red_circle 🔴 large_green_circle 🟢 large_yellow_circle 🟡 white_circle ⚪ ok 🆗 new 🆕 sos 🆘 bulb 💡 memo 📝 calendar 📅 package 📦 truck 🚚 dress 👗 shopping_bags 🛍️ moneybag 💰 dollar 💵 credit_card 💳 chart_with_upwards_trend 📈 chart_with_downwards_trend 📉 mag 🔍 lock 🔒 key 🔑 bell 🔔 hourglass ⏳ alarm_clock ⏰ coffee ☕ pizza 🍕 beer 🍺 sunny ☀️ rainbow 🌈 bug 🐛 palm_tree 🌴 house 🏠 house_with_garden 🏡 airplane ✈️ car 🚗 bus 🚌 train 🚆 spiral_calendar_pad 🗓️ date 📆 face_with_thermometer 🤒 zzz 💤 no_entry 🚫 no_entry_sign 🚫 hamburger 🍔 sandwich 🥪 fork_and_knife 🍴 headphones 🎧 speech_balloon 💬 computer 💻 desktop_computer 🖥️ telephone_receiver 📞 iphone 📱 watch ⌚ beach_with_umbrella 🏖️ umbrella ☂️ cloud ☁️ snowflake ❄️ mountain ⛰️ books 📚 book 📖 pencil2 ✏️ construction 🚧 rotating_light 🚨 dart 🎯 microphone 🎤 video_camera 📹 tv 📺 baby 👶 dog 🐶 cat 🐱 handshake 🤝 raised_hand_with_fingers_splayed 🖐️ no_bell 🔕 do_not_disturb 🚫 stopwatch ⏱️ gear ⚙️ package 📦 scales ⚖️ lock 🔒 hospital 🏥 pill 💊 mortar_board 🎓 briefcase 💼 yum 😋 sweat 😓 tired_face 😫 smiley 😃"
  .split(" ").forEach((tok, i, a) => { if (i % 2 === 0) UNI[tok] = a[i + 1]; });

const esc = (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

function emojiHtml(name) {
  name = name.split("::")[0];
  let v = S.custom[name];
  for (let i = 0; typeof v === "string" && v.startsWith("alias:") && i < 5; i++) {
    const a = v.slice(6);
    if (UNI[a]) return UNI[a];
    v = S.custom[a];
  }
  if (typeof v === "string" && v.startsWith("https://")) return `<img class="emoji" alt=":${esc(name)}:" src="${esc(v)}">`;
  return UNI[name] || `:${esc(name)}:`;
}

// Slack mrkdwn -> safe HTML. Everything is escaped first; only our own tags are produced.
function render(text) {
  let h = esc(text);
  h = h.replace(/&lt;@([UW][A-Z0-9]+)(?:\|[^&]*?)?&gt;/g, (_, id) => `<span class="mention">@${esc(S.names[id] || id)}</span>`);
  h = h.replace(/&lt;!(channel|here|everyone)&gt;/g, '<span class="mention">@$1</span>');
  h = h.replace(/&lt;#C[A-Z0-9]+\|([^&]+?)&gt;/g, '<span class="mention">#$1</span>');
  h = h.replace(/&lt;(https?:\/\/[^|&\s]+?)(?:\|([^&]+?))?&gt;/g, (_, u, l) => `<a href="${u}" target="_blank" rel="noopener noreferrer">${l || u}</a>`);
  h = h.replace(/`([^`\n]+)`/g, "<code>$1</code>");
  h = h.replace(/(^|\W)\*([^*\n]+)\*(?=\W|$)/g, "$1<b>$2</b>");
  h = h.replace(/(^|\W)_([^_\n]+)_(?=\W|$)/g, "$1<i>$2</i>");
  // :emoji: only in text between tags, never inside attributes
  return h.split(/(<[^>]+>)/).map((p, i) => i % 2 ? p : p.replace(/:([a-z0-9_+\-]+(?:::skin-tone-\d)?):/g, (m, n) => { const e = emojiHtml(n); return e.startsWith(":") ? m : e; })).join("");
}

// ---------- views ----------
const mainView = () => S.current && { box: $("messages"), map: S.msgs, channel: S.current, thread: false };
const threadView = () => S.thread && { box: $("thread-msgs"), map: S.thread.msgs, channel: S.thread.channel, thread: true };
const views = () => [mainView(), threadView()].filter(Boolean);

const dayKey = (ts) => { const d = new Date(parseFloat(ts) * 1000); return `${d.getFullYear()}-${d.getMonth() + 1}-${d.getDate()}`; };
function dayLabel(ts) {
  const d = new Date(parseFloat(ts) * 1000), now = new Date(), yest = new Date(now - 864e5);
  if (dayKey(ts) === dayKey(now / 1000)) return "Today";
  if (dayKey(ts) === dayKey(yest / 1000)) return "Yesterday";
  return d.toLocaleDateString([], { weekday: "long", month: "long", day: "numeric", year: d.getFullYear() === now.getFullYear() ? undefined : "numeric" });
}
const authorOf = (m) => m.user || m.bot_id || m.username || "";
// a message continues the previous one (no repeated name/avatar) if the same author wrote it within 5 minutes, same day
const continues = (m, prev) => !!prev && !!authorOf(m) && authorOf(m) === authorOf(prev) && dayKey(m.ts) === dayKey(prev.ts) && parseFloat(m.ts) - parseFloat(prev.ts) < 300;
function dayEl(ts) { const d = document.createElement("div"); d.className = "dayline"; d.dataset.day = dayKey(ts); d.textContent = dayLabel(ts); return d; }

// Oldest-first messages -> DOM nodes with day dividers and grouped (continued) messages.
function buildNodes(v, list, prev) {
  const frag = document.createDocumentFragment();
  for (const m of list) {
    if (!prev || dayKey(m.ts) !== dayKey(prev.ts)) frag.append(dayEl(m.ts));
    frag.append(msgEl(m, v, continues(m, prev) ? prev : null));
    prev = m;
  }
  return frag;
}
const prevMsgOf = (v, el) => { const p = el.previousElementSibling; return p && p.classList.contains("msg") ? v.map.get(p.dataset.ts) || null : null; };
function lastMsgOf(v) { let e = v.box.lastElementChild; while (e && !e.classList.contains("msg")) e = e.previousElementSibling; return e ? v.map.get(e.dataset.ts) || null : null; }

function paint(v, ts) {
  const el = v.box.querySelector(`.msg[data-ts="${ts}"]`);
  if (!el) return;
  const m = v.map.get(ts);
  if (m) { const prev = prevMsgOf(v, el); el.replaceWith(msgEl(m, v, continues(m, prev) ? prev : null)); return; }
  // removed: tidy a now-empty day divider, and let the next message take over the header if it was grouped
  const prevEl = el.previousElementSibling, nextEl = el.nextElementSibling;
  el.remove();
  if (prevEl?.classList.contains("dayline") && (!nextEl || nextEl.classList.contains("dayline"))) prevEl.remove();
  if (nextEl?.classList.contains("msg") && v.map.has(nextEl.dataset.ts)) paint(v, nextEl.dataset.ts);
}

function appendMsg(v, m) {
  if (v.map.has(m.ts)) return;
  const prev = lastMsgOf(v);
  v.map.set(m.ts, m);
  const atBottom = v.box.scrollHeight - v.box.scrollTop - v.box.clientHeight < 80;
  v.box.append(buildNodes(v, [m], prev));
  if (atBottom) v.box.scrollTop = v.box.scrollHeight;
  else if (!v.thread && m.user !== S.me?.user_id) showPill();
}

// Older page goes on top; fix the seam (day divider and grouping) between it and what's already there.
function prependMsgs(v, list) {
  if (!list.length) return;
  const box = v.box, last = list[list.length - 1], frag = buildNodes(v, list, null);
  let first = box.firstElementChild;
  if (first?.classList.contains("dayline") && first.dataset.day === dayKey(last.ts)) { first.remove(); first = box.firstElementChild; }
  box.prepend(frag);
  if (first?.classList.contains("msg")) { const m = v.map.get(first.dataset.ts); if (m) first.replaceWith(msgEl(m, v, continues(m, last) ? last : null)); }
}

const btn = (label, title, fn) => { const b = document.createElement("button"); b.type = "button"; b.textContent = label; b.title = title; b.onclick = fn; return b; };
const ibtn = (icon, title, fn) => { const b = document.createElement("button"); b.type = "button"; b.innerHTML = ico(icon, 15); b.title = title; b.onclick = fn; return b; };

const hueOf = (str) => { let h = 0; for (const ch of String(str)) h = (h * 31 + ch.charCodeAt(0)) % 360; return h; };
const authorName = (m) => S.names[m.user] || m.username || m.bot_profile?.name || m.user || "app";
const timeOf = (ts) => new Date(parseFloat(ts) * 1000).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

// Profile picture with a coloured-initial fallback underneath (shows while loading, and if there is no/failed image).
function avatarEl(m) {
  const d = document.createElement("div");
  d.className = "av";
  const name = authorName(m);
  d.style.setProperty("--h", hueOf(authorOf(m) || name));
  d.textContent = (name.trim()[0] || "?").toUpperCase();
  const url = S.avatars[m.user] || m.bot_profile?.icons?.image_48 || m.icons?.image_48 || "";
  if (url.startsWith("https://")) {
    const i = new Image();
    i.alt = ""; i.loading = "lazy"; i.decoding = "async"; i.src = url;
    i.onerror = () => i.remove();
    d.append(i);
  }
  return d;
}

function msgEl(m, v, cont) {
  const d = document.createElement("div");
  d.className = "msg" + (cont ? " cont" : "");
  d.dataset.ts = m.ts;
  const col = document.createElement("div");
  col.className = "mc";
  if (cont) {
    const a = document.createElement("div");
    a.className = "av"; a.innerHTML = `<div class="hts">${timeOf(m.ts)}</div>`;
    d.append(a);
  } else {
    d.append(avatarEl(m));
    const h = document.createElement("div");
    h.className = "mh"; h.innerHTML = `<span class="who">${esc(authorName(m))}</span><span class="ts">${timeOf(m.ts)}</span>`;
    col.append(h);
  }
  const body = document.createElement("div");
  body.className = "body";
  const rich = renderRich(m);                    // Block Kit / attachments / link previews (rich.js)
  if (rich?.blocks) body.append(rich.blocks);     // blocks replace the text, as they do in Slack
  else body.innerHTML = render(m.text || "");
  if (m.edited) body.insertAdjacentHTML("beforeend", ' <span class="edited" title="View edit history">(edited)</span>');
  body.querySelector(".edited")?.addEventListener("click", () => showHistory(v.channel, m));
  col.append(body);
  if (rich?.attachments) col.append(rich.attachments);
  for (const f of m.files || []) col.append(fileEl(f));
  if (m.reactions?.length) col.append(reactionsEl(m, v));
  if (!v.thread && m.reply_count) {
    const a = document.createElement("a");
    const fresh = threadUnread(v.channel, m.thread_ts || m.ts);
    a.className = "replies" + (fresh ? " unread" : "");
    a.textContent = `${m.reply_count} ${m.reply_count === 1 ? "reply" : "replies"}${fresh ? " · new" : ""}`;
    a.onclick = () => openThread(m);
    col.append(a);
  }
  d.append(col);
  const bar = document.createElement("div");
  bar.className = "actions";
  bar.append(ibtn("smile", "Add reaction", (e) => pickEmoji(e.currentTarget, (n) => toggle(v.channel, m.ts, n))));
  if (!v.thread) bar.append(ibtn("thread", "Reply in thread", () => openThread(m)));
  bar.append(ibtn("link", "Copy link to message", () => copyLink(v, m)));
  if (m.user === S.me.user_id) {
    if (!m.subtype) bar.append(ibtn("edit", "Edit", () => startEdit(v, m)));
    bar.append(ibtn("trash", "Delete", () => askDelete(v, m)));
  }
  d.append(bar);
  return d;
}

// "N new messages" pill when you've scrolled up and something arrives
function showPill() { S.pill++; const p = $("new-pill"); p.innerHTML = `${ico("down", 14)} ${S.pill} new message${S.pill === 1 ? "" : "s"}`; p.hidden = false; }
function hidePill() { S.pill = 0; $("new-pill").hidden = true; }
$("new-pill").onclick = () => { const b = $("messages"); b.scrollTop = b.scrollHeight; hidePill(); };

// ---------- edit / delete ----------
function startEdit(v, m) {
  const el = v.box.querySelector(`[data-ts="${m.ts}"]`);
  const body = el?.querySelector(".body");
  if (!body) return;
  const ta = document.createElement("textarea");
  const { shown, picks } = fromSlackForEdit(m.text || "");
  ta.className = "edit"; ta.value = shown; ta.rows = Math.min(8, ta.value.split("\n").length + 1);
  const hint = document.createElement("div");
  hint.className = "ts"; hint.textContent = "Enter to save · Shift+Enter for a new line · Esc to cancel";
  body.replaceWith(ta); ta.after(hint);
  ta.focus(); ta.setSelectionRange(ta.value.length, ta.value.length);
  ta.addEventListener("keydown", async (e) => {
    if (e.key === "Escape") return paint(v, m.ts);
    if (e.key !== "Enter" || e.shiftKey || e.isComposing) return;
    e.preventDefault();
    const typed = ta.value.trim();
    if (typed === shown.trim()) return paint(v, m.ts);
    if (!typed) { toast("A message can't be empty — delete it instead"); return; }
    const text = toSlackText(typed, picks);
    ta.disabled = true;
    try {
      await invoke("edit_message", { channel: v.channel, ts: m.ts, text });
      const cur = findMsg(v.channel, m.ts) || m;
      upsert(v.channel, { ...cur, text, edited: { user: S.me.user_id } });   // the echo event will confirm
    } catch (err) { ta.disabled = false; toast("Edit failed: " + err, 6000); }
  });
}

function askDelete(v, m) {
  const el = v.box.querySelector(`[data-ts="${m.ts}"]`);
  if (!el || el.querySelector(".confirm")) return;
  const c = document.createElement("div");
  c.className = "confirm";
  const del = btn("Delete", "", async () => {
    del.disabled = true;
    try { await invoke("delete_message", { channel: v.channel, ts: m.ts }); remove(v.channel, m.ts); }
    catch (err) { del.disabled = false; toast("Delete failed: " + err, 6000); }
  });
  del.classList.add("danger");
  c.append("Delete this message? ", del, btn("Cancel", "", () => c.remove()));
  (el.querySelector(".mc") || el).append(c);
}

// Up-arrow in an empty composer edits your most recent message there (like Slack).
function editLast(c) {
  const v = views().find((x) => x.channel === c.channel && x.thread === !!c.threadTs);
  if (!v) return;
  const mine = [...v.map.values()].filter((m) => m.user === S.me.user_id && !m.subtype).sort((a, b) => (a.ts < b.ts ? 1 : -1))[0];
  if (mine) startEdit(v, mine);
}

// ---------- reactions ----------
function mutate(rs, name, user, add) {
  const i = rs.findIndex((r) => r.name === name);
  if (add) {
    if (i < 0) rs.push({ name, count: 1, users: [user] });
    else if (!rs[i].users.includes(user)) { rs[i].users.push(user); rs[i].count++; }
  } else if (i >= 0) {
    const r = rs[i], j = r.users.indexOf(user);
    if (j >= 0) r.users.splice(j, 1);
    r.count = Math.max(0, r.count - 1);
    if (r.count === 0) rs.splice(i, 1);
  }
}

function applyReaction(channel, ts, name, user, add) {
  for (const v of views()) {
    if (v.channel !== channel) continue;
    const m = v.map.get(ts);
    if (!m) continue;
    mutate((m.reactions ||= []), name, user, add);
    paint(v, ts);
  }
}

const findMsg = (channel, ts) => views().find((v) => v.channel === channel && v.map.has(ts))?.map.get(ts);

async function toggle(channel, ts, name) {
  const mine = !!findMsg(channel, ts)?.reactions?.find((r) => r.name === name)?.users.includes(S.me.user_id);
  applyReaction(channel, ts, name, S.me.user_id, !mine);          // optimistic; the echo event is idempotent
  try { await invoke("react", { channel, ts, name, add: !mine }); }
  catch (e) { applyReaction(channel, ts, name, S.me.user_id, mine); toast("Reaction failed: " + e); }
}

function reactionsEl(m, v) {
  const row = document.createElement("div");
  row.className = "reactions";
  for (const r of m.reactions) {
    const b = document.createElement("button");
    b.type = "button";
    const mine = r.users.includes(S.me.user_id);
    b.className = "pill" + (mine ? " mine" : "");
    b.innerHTML = `${emojiHtml(r.name)} ${r.count}`;
    b.title = r.users.slice(0, 10).map((u) => S.names[u] || u).join(", ") + (r.users.length > 10 ? "…" : "");
    b.onclick = () => toggle(v.channel, m.ts, r.name);
    row.append(b);
  }
  return row;
}

function pickEmoji(anchor, cb) {
  const p = $("picker"), q = $("picker-q"), g = $("picker-grid");
  const r = anchor.getBoundingClientRect();
  p.style.left = Math.max(8, Math.min(r.left, innerWidth - 300)) + "px";
  p.style.top = Math.max(8, Math.min(r.bottom + 4, innerHeight - 320)) + "px";
  p.hidden = false;
  const draw = () => {
    const f = q.value.toLowerCase().replace(/:/g, "");
    g.textContent = "";
    for (const n of [...Object.keys(UNI), ...Object.keys(S.custom)].filter((n) => !f || n.includes(f)).slice(0, 160)) {
      const b = document.createElement("button");
      b.type = "button"; b.innerHTML = emojiHtml(n); b.title = ":" + n + ":";
      b.onclick = () => { p.hidden = true; cb(n); };
      g.append(b);
    }
  };
  q.value = ""; q.oninput = draw; draw(); q.focus();
}
document.addEventListener("mousedown", (e) => {
  const p = $("picker");
  if (!p.hidden && !p.contains(e.target) && !e.target.closest(".actions") && !e.target.closest(".composer")) p.hidden = true;
});

// ---------- files ----------
const fmtSize = (n) => n > 1e6 ? (n / 1e6).toFixed(1) + " MB" : Math.max(1, Math.round(n / 1e3)) + " KB";

const blobs = new Map(); // url -> blob url; small LRU so memory stays bounded
async function blobUrl(url, mime) {
  if (blobs.has(url)) { const u = blobs.get(url); blobs.delete(url); blobs.set(url, u); return u; }
  const buf = await invoke("fetch_file", { url });
  const u = URL.createObjectURL(new Blob([buf], { type: mime || "image/png" }));
  blobs.set(url, u);
  if (blobs.size > 80) { const [k, old] = blobs.entries().next().value; blobs.delete(k); URL.revokeObjectURL(old); }
  return u;
}

const lazy = new IntersectionObserver((entries) => {
  for (const e of entries) {
    if (!e.isIntersecting) continue;
    lazy.unobserve(e.target);
    blobUrl(e.target.dataset.src, e.target.dataset.mime).then((u) => (e.target.src = u)).catch(() => (e.target.alt = "⚠ couldn't load " + (e.target.alt || "image")));
  }
}, { rootMargin: "300px" });

function fileEl(f) {
  const d = document.createElement("div");
  if ((f.mimetype || "").startsWith("image/") && f.thumb_360) {
    const i = document.createElement("img");
    i.className = "thumb"; i.alt = f.name || "image"; i.dataset.src = f.thumb_360;
    i.onclick = () => lightbox(f);
    lazy.observe(i);
    d.append(i);
  } else {
    const a = document.createElement("a");
    a.className = "chip";
    a.textContent = `📎 ${f.name || "file"}${f.size ? ` (${fmtSize(f.size)})` : ""}`;
    a.onclick = async () => {
      if (!f.url_private) return toast("No download link for this file");
      try { toast("Saved to " + await invoke("download_file", { url: f.url_private, name: f.name || "file" }), 6000); }
      catch (e) { toast("Download failed: " + e); }
    };
    d.append(a);
  }
  return d;
}

async function lightbox(f) {
  const o = document.createElement("div");
  o.id = "lightbox";
  const close = () => { o.remove(); document.removeEventListener("keydown", onKey); };
  const onKey = (e) => e.key === "Escape" && close();
  o.onclick = close; document.addEventListener("keydown", onKey);
  const i = document.createElement("img");
  i.alt = f.name || "";
  o.append(i); document.body.append(o);
  try { i.src = await blobUrl(f.url_private || f.thumb_360, f.mimetype); } catch (e) { close(); toast("Couldn't load image: " + e); }
}

async function uploadAll(files, ctx, ta) {
  const c = ctx();
  if (!c) return;
  let comment = ta._slack ? ta._slack() : ta.value.trim();
  if (comment) ta.value = "";
  for (const f of files) {
    const name = f.name || "image.png";
    if (f.size > MAX_UPLOAD) { toast(`${name} is over 100 MB`); continue; }
    toast(`Uploading ${name}…`, 0);
    try {
      const buf = new Uint8Array(await f.arrayBuffer());
      await invoke("upload", buf, { headers: { "x-channel": c.channel, "x-filename": encodeURIComponent(name), "x-thread": c.threadTs || "", "x-comment": encodeURIComponent(comment) } });
      toast("Uploaded " + name);
    } catch (e) { toast("Upload failed: " + e, 6000); }
    comment = "";
  }
}

// ---------- composer ----------
// ---------- composer: @mention / #channel autocomplete, and correct Slack escaping ----------
const escRe = (x) => x.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const escHtml = (x) => x.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
// markup Slack already understands, which must not be escaped again
const TOKEN = /(<(?:[@#!][^>\s]*|https?:\/\/[^>\s]+|mailto:[^>\s]+)>|&(?:amp|lt|gt);)/g;

// What Slack needs on the wire: & < > escaped (outside its own markup), picked @names as <@U…>,
// #channels as <#C…>, and @here / @channel / @everyone as broadcasts.
function toSlackText(text, picks) {
  let t = text.split(TOKEN).map((part, i) => (i % 2 ? part : escHtml(part))).join("");
  for (const [shown, token] of [...picks].sort((a, b) => b[0].length - a[0].length))
    t = t.replace(new RegExp(escRe(escHtml(shown)) + "(?![\\p{L}\\p{N}_])", "gu"), () => token);
  return t.replace(/(^|\s)@(channel|here|everyone)(?![\p{L}\p{N}_])/gu, "$1<!$2>");
}

// Editing: show names instead of <@U123>, and remember the mapping so saving restores the markup.
function fromSlackForEdit(raw) {
  const picks = new Map();
  const shown = raw
    .replace(/<@([UW][A-Z0-9]+)(?:\|[^>]*)?>/g, (m, id) => { const n = "@" + (S.names[id] || id); picks.set(n, m); return n; })
    .replace(/<#(C[A-Z0-9]+)(?:\|([^>]*))?>/g, (m, id, nm) => { const n = "#" + (nm || S.chans.find((c) => c.id === id)?.label || id); picks.set(n, m); return n; })
    .replace(/<!(here|channel|everyone)>/g, "@$1");
  return { shown, picks };
}

const AC = { ta: null, items: [], i: 0, start: 0, picks: null };
const acClose = () => { $("ac").hidden = true; AC.items = []; };
function acCandidates(kind, q) {
  q = q.toLowerCase();
  if (kind === "#") return S.chans.filter((c) => !c.is_dm && c.label.toLowerCase().includes(q)).sort((a, b) => Number(b.label.toLowerCase().startsWith(q)) - Number(a.label.toLowerCase().startsWith(q))).slice(0, 8).map((c) => ({ label: c.label, shown: "#" + c.label, token: `<#${c.id}>` }));
  const out = ["here", "channel"].filter((w) => w.startsWith(q)).map((w) => ({ label: w, sub: "notify everyone here", shown: "@" + w, special: true }));
  const names = Object.entries(S.names), hit = [];
  for (const pass of [(n) => n.toLowerCase().startsWith(q), (n) => n.toLowerCase().includes(q)])
    for (const [id, n] of names) { if (hit.length >= 8) break; if (pass(n) && !hit.some((h) => h.id === id)) hit.push({ id, label: n, shown: "@" + n, token: `<@${id}>` }); }
  return [...out, ...hit].slice(0, 8);
}
function acRender() {
  const pop = $("ac"), r = AC.ta.getBoundingClientRect();
  pop.style.left = Math.max(8, r.left) + "px"; pop.style.bottom = innerHeight - r.top + 6 + "px"; pop.style.top = "auto";
  pop.innerHTML = AC.items.map((it, i) => `<div class="it${i === AC.i ? " sel" : ""}" data-i="${i}">${it.id ? `<span class="av" style="--h:${hueOf(it.id)}">${esc((it.label[0] || "?").toUpperCase())}${S.avatars[it.id] ? `<img src="${esc(S.avatars[it.id])}" alt="">` : ""}</span>` : ""}<span>${esc(it.shown)}</span>${it.sub ? `<small>${esc(it.sub)}</small>` : ""}</div>`).join("");
  pop.hidden = false;
}
function acUpdate(ta, picks) {
  const before = ta.value.slice(0, ta.selectionStart), m = before.match(/(^|\s)([@#])([^\s@#]{0,30})$/u);
  if (!m) return acClose();
  const items = acCandidates(m[2], m[3]);
  if (!items.length) return acClose();
  Object.assign(AC, { ta, items, i: 0, start: before.length - m[3].length - 1, picks });
  acRender();
}
function acPick(i) {
  const it = AC.items[i], ta = AC.ta;
  if (!it) return;
  const ins = it.shown + " ", pos = ta.selectionStart;
  ta.value = ta.value.slice(0, AC.start) + ins + ta.value.slice(pos);
  ta.selectionStart = ta.selectionEnd = AC.start + ins.length;
  if (!it.special) AC.picks.set(it.shown, it.token);
  acClose(); ta.focus();
}
$("ac").addEventListener("mousedown", (e) => { const it = e.target.closest(".it"); if (it) { e.preventDefault(); acPick(Number(it.dataset.i)); } });

function buildComposer(form, ctx) {
  form.innerHTML = `<button type="button" class="ico" title="Attach a file">${ico("paperclip", 18)}</button><button type="button" class="ico" title="Emoji">${ico("smile", 18)}</button><textarea rows="1" placeholder="Message"></textarea><input type="file" multiple hidden>`;
  const [attach, emo] = form.querySelectorAll("button"), ta = form.querySelector("textarea"), fi = form.querySelector("input");
  const picks = new Map();                       // "@Ann Lee" -> "<@U123>" for the names chosen from the autocomplete
  ta._slack = () => toSlackText(ta.value.trim(), picks);
  attach.onclick = () => fi.click();
  fi.onchange = async () => { const fs = [...fi.files]; fi.value = ""; await uploadAll(fs, ctx, ta); };
  emo.onclick = () => pickEmoji(emo, (n) => { ta.value += `:${n}:`; ta.focus(); });
  ta.addEventListener("input", () => acUpdate(ta, picks));
  ta.addEventListener("blur", () => setTimeout(acClose, 120));
  ta.addEventListener("keydown", async (e) => {
    if (!$("ac").hidden && AC.ta === ta) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") { e.preventDefault(); AC.i = (AC.i + (e.key === "ArrowDown" ? 1 : AC.items.length - 1)) % AC.items.length; acRender(); return; }
      if (e.key === "Enter" || e.key === "Tab") { e.preventDefault(); acPick(AC.i); return; }
      if (e.key === "Escape") { e.preventDefault(); acClose(); return; }
    }
    if (e.key === "ArrowUp" && !ta.value) { const c = ctx(); if (c) { e.preventDefault(); editLast(c); } return; }
    if (e.key !== "Enter" || e.shiftKey || e.isComposing) return;
    e.preventDefault();
    const raw = ta.value.trim(), c = ctx();
    if (!raw || !c) return;
    const text = toSlackText(raw, picks);
    ta.value = ""; acClose();
    try {
      await invoke("send", { channel: c.channel, text, threadTs: c.threadTs || null });
      picks.clear();
      if (S.context && !c.threadTs && c.channel === S.current) { const cc = S.chans.find((x) => x.id === S.current); if (cc) open(cc); }   // back to live so you see your message
    }
    catch (err) { ta.value = raw; toast("Send failed: " + err); }
  });
  ta.addEventListener("paste", (e) => {
    const files = [...(e.clipboardData?.files || [])];
    if (files.length) { e.preventDefault(); uploadAll(files, ctx, ta); }
  });
  form.addEventListener("submit", (e) => e.preventDefault());
  return ta;
}

const mainCtx = () => S.current && { channel: S.current };
const threadCtx = () => S.thread && { channel: S.thread.channel, threadTs: S.thread.ts };
const mainTa = buildComposer($("composer"), mainCtx);
const threadTa = buildComposer($("thread-composer"), threadCtx);

// drag & drop files onto the message areas
for (const [id, ctx, ta] of [["messages", mainCtx, mainTa], ["thread-msgs", threadCtx, threadTa]]) {
  const el = $(id);
  el.addEventListener("dragover", (e) => { e.preventDefault(); document.body.classList.add("drop"); });
  el.addEventListener("dragleave", () => document.body.classList.remove("drop"));
  el.addEventListener("drop", (e) => { e.preventDefault(); document.body.classList.remove("drop"); uploadAll([...e.dataTransfer.files], ctx, ta); });
}

// ---------- threads ----------
async function openThread(m) {
  const ts = m.thread_ts || m.ts;
  S.thread = { channel: S.current, ts, msgs: new Map() };
  invoke("set_viewing_thread", { channel: S.current, threadTs: ts }).catch(() => {});
  invoke("mark_thread_read", { channel: S.current, threadTs: ts }).catch(() => {});
  $("main").classList.add("thread-open");
  $("thread").hidden = false;
  $("thread-msgs").textContent = "";
  try {
    const rs = await invoke("replies", { channel: S.thread.channel, ts });
    if (!S.thread || S.thread.ts !== ts) return;
    for (const r of rs) S.thread.msgs.set(r.ts, r);
    $("thread-msgs").append(buildNodes(threadView(), [...S.thread.msgs.values()], null));
    $("thread-msgs").scrollTop = $("thread-msgs").scrollHeight;
  } catch (e) { toast("Couldn't load thread: " + e); }
  threadTa.focus();
}

function closeThread() {
  if (S.thread) invoke("set_viewing_thread", { channel: null, threadTs: null }).catch(() => {});
  S.thread = null;
  $("thread").hidden = true;
  $("main").classList.remove("thread-open");
}
$("thread-close").onclick = closeThread;

// ---------- read state sync ----------
// Moves Slack's read cursor to the newest message once you're looking at the bottom of the
// focused channel, so other devices clear their unread badges too.
let markTimer;
function markRead() {
  clearTimeout(markTimer);
  markTimer = setTimeout(() => {
    const ch = S.current;
    if (!ch || S.context || !document.hasFocus() || !S.msgs.size) return;   // not at the real bottom while in a context view
    const box = $("messages");
    if (box.scrollHeight - box.scrollTop - box.clientHeight > 120) return;
    let ts = "";
    for (const k of S.msgs.keys()) if (k > ts) ts = k;
    if (S.marked[ch] === ts) return;
    S.marked[ch] = ts;
    invoke("mark_read", { channel: ch, ts }).catch(() => { delete S.marked[ch]; });
  }, 400);
}

// Re-check unread state with Slack: everything at startup, then just the unread ones on focus
// (clears badges you already read on your phone/other device).
function syncUnread(all) {
  if (!all && (!S.unread.size || Date.now() - S.lastScan < 30000)) return;
  S.lastScan = Date.now();
  invoke("refresh_unread", { channels: all ? null : [...S.unread] }).catch(() => {});
}
window.addEventListener("focus", () => {
  markRead(); syncUnread(false);
  if (S.thread) invoke("mark_thread_read", { channel: S.thread.channel, threadTs: S.thread.ts }).catch(() => {});
});

async function open(c, aroundTs) {
  closeThread();
  S.current = c.id; S.oldest = null; S.done = false; S.msgs = new Map(); clearUnread(c.id); hidePill();
  S.context = aroundTs ? { ts: aroundTs } : null;      // viewing a window around a search result, not the live bottom
  $("context-bar").hidden = !aroundTs;
  invoke("set_current", { channel: c.id }).catch(() => {});
  $("chan-name").textContent = (c.is_dm ? "" : "# ") + c.label;
  drawChanMute(); drawChanPresence();
  $("composer").hidden = false; $("messages").textContent = "";
  drawChannels();
  await loadMore(true);
  mainTa.focus();
  markRead();
}

// Pages backwards; keeps scroll position stable when prepending.
async function loadMore(first) {
  if (S.loading || S.done || !S.current) return;
  S.loading = true;
  const ch = S.current, box = $("messages");
  try {
    const around = first && S.context ? S.context.ts : null;
    const page = around ? await invoke("history_around", { channel: ch, ts: around }) : await invoke("history", { channel: ch, before: S.oldest });
    if (ch !== S.current) return;
    if (!page.length) { S.done = true; return; }
    S.oldest = page[page.length - 1].ts;
    const prevH = box.scrollHeight, v = mainView(), asc = page.slice().reverse();
    for (const m of asc) S.msgs.set(m.ts, m);
    prependMsgs(v, asc);
    noteActive(ch, page[0].ts);
    if (around) {
      const el = box.querySelector(`[data-ts="${around}"]`);
      el ? flash(el) : toast("That message isn't available any more (it may have been deleted)", 5000);
    } else box.scrollTop = first ? box.scrollHeight : box.scrollTop + (box.scrollHeight - prevH);
  } catch (e) { toast("Couldn't load messages: " + e); }
  finally { S.loading = false; }
}
$("messages").addEventListener("scroll", (e) => {
  const b = e.target;
  if (b.scrollTop < 200) loadMore(false);
  if (b.scrollHeight - b.scrollTop - b.clientHeight < 80) hidePill();
  markRead();
});

$("filter").addEventListener("input", () => drawChannels());
$("filter").addEventListener("keydown", (e) => {
  if (e.key === "Enter") { const c = S.chans.find((c) => c.label.toLowerCase().includes($("filter").value.toLowerCase())); if (c) { $("filter").value = ""; open(c); } }
  if (e.key === "Escape") { $("filter").value = ""; drawChannels(); if (!$("composer").hidden) mainTa.focus(); }
});
document.addEventListener("keydown", (e) => { if (e.ctrlKey && e.key === "k") { e.preventDefault(); $("filter").focus(); } });

function drawMute() {
  $("mute").innerHTML = ico(S.muted ? "bell-off" : "bell");
  $("mute").classList.toggle("on", S.muted);
  $("mute").title = S.muted ? "Desktop notifications are off (click to turn on)" : "Desktop notifications are on (click to turn off)";
}
$("mute").onclick = () => {
  S.muted = !S.muted; localStorage.setItem("muted", S.muted ? "1" : "0");
  invoke("set_muted", { muted: S.muted }); drawMute();
};

// ---------- live events ----------
function upsert(channel, msg) {
  for (const v of views()) if (v.channel === channel && v.map.has(msg.ts)) { v.map.set(msg.ts, structuredClone(msg)); paint(v, msg.ts); }
}
function remove(channel, ts) {
  for (const v of views()) if (v.channel === channel && v.map.delete(ts)) paint(v, ts);
}

function onEvent(ev) {
  if (ev.type === "user_change" && ev.user?.id) {               // a person's profile changed: picture, name, status
    const u = ev.user, p = u.profile || {};
    S.names[u.id] = u.real_name || p.real_name || u.name || S.names[u.id];
    if (String(p.image_48 || "").startsWith("https://")) S.avatars[u.id] = p.image_48;
    p.status_emoji || p.status_text ? (S.status[u.id] = { emoji: p.status_emoji || "", text: p.status_text || "" }) : delete S.status[u.id];
    drawChannels(); drawChanPresence();
    return;
  }
  if (ev.type === "reaction_added" || ev.type === "reaction_removed") {
    if (ev.item?.type === "message") applyReaction(ev.item.channel, ev.item.ts, ev.reaction, ev.user, ev.type === "reaction_added");
    return;
  }
  if (ev.type !== "message") return;
  if (ev.subtype === "message_changed") return upsert(ev.channel, ev.message);
  if (ev.subtype === "message_deleted") return remove(ev.channel, ev.deleted_ts);
  if (ev.subtype && !["file_share", "thread_broadcast", "bot_message"].includes(ev.subtype)) return;

  const isReply = ev.thread_ts && ev.thread_ts !== ev.ts;
  if (isReply) {
    const t = S.thread;
    if (t && t.channel === ev.channel && t.ts === ev.thread_ts) appendMsg(threadView(), ev);
    const parent = ev.channel === S.current && S.msgs.get(ev.thread_ts);
    if (parent) {
      const seen = (parent._seen ||= new Set());
      if (!seen.has(ev.ts)) { seen.add(ev.ts); parent.reply_count = (parent.reply_count || 0) + 1; paint(mainView(), parent.ts); }
    }
    if (ev.subtype !== "thread_broadcast") return;
  }
  if (ev.channel === S.current) { if (!S.context) { appendMsg(mainView(), ev); markRead(); } }
  else if (ev.user !== S.me?.user_id && !isReply) {
    const mode = muteMode(ev.channel), mention = mentionsMe(ev.text) || !!ev.brisk_keyword;
    if (mode === "all" || mode === "everything" || (mode === "mentions" && mention)) bumpUnread(ev.channel, mention);
  }
  if (!isReply) noteActive(ev.channel, ev.ts);
}
listen("slack-event", ({ payload }) => { try { onEvent(payload); } catch (e) { console.error(e); } });

// ---------- notification click-through ----------
// Rust emits this when a desktop notification is clicked: jump to the conversation (and thread).
async function jumpTo(channel, threadTs) {
  const c = S.chans.find((x) => x.id === channel);
  if (!c) return;
  $("filter").value = "";
  if (S.current !== c.id) await open(c); else drawChannels();
  if (threadTs) openThread({ ts: threadTs, thread_ts: threadTs });
}
listen("open-conversation", ({ payload }) => jumpTo(payload?.channel, payload?.thread_ts));

// ---------- thread read state (local to Brisk: Slack has no public API for it) ----------
// Rust tracks replies in threads you started, replied in, or were @mentioned in, and pushes the list.
listen("threads-changed", ({ payload }) => {
  S.threads = payload || [];
  drawChannels();
  const v = mainView();
  if (v) for (const m of v.map.values()) if (m.reply_count) paint(v, m.ts);   // refresh "new" markers
});

// ---------- links: open in the default browser ----------
function openExternal(url) {
  if (/^https?:\/\//i.test(url)) invoke("plugin:opener|open_url", { url }).catch((e) => toast("Couldn't open link: " + e));
}
document.addEventListener("click", (e) => {
  const a = e.target.closest("a[href]");
  if (!a || !/^https?:/i.test(a.href)) return;
  e.preventDefault();
  const t = parseSlackLink(a.href);                  // a link to a message in a conversation we can open: show it here
  if (t && S.chans.some((c) => c.id === t.channel)) jumpToMessage(t.channel, t.ts, t.threadTs);
  else openExternal(a.href);
});

// ---------- message links: copy, and open Slack message links inside Brisk ----------
// Same format Slack uses, so it works for anyone with access: <workspace>/archives/<channel>/p<ts without the dot>,
// plus ?thread_ts=<parent>&cid=<channel> for a reply inside a thread. Built locally: no API call, no rate limit.
function messageLink(channel, m) {
  const base = String(S.me?.url || "").replace(/\/+$/, "");
  if (!base) return null;
  const parent = m.thread_ts && m.thread_ts !== m.ts ? `?thread_ts=${m.thread_ts}&cid=${channel}` : "";
  return `${base}/archives/${channel}/p${m.ts.replace(".", "")}${parent}`;
}
function parseSlackLink(href) {
  try {
    const u = new URL(href), mine = S.me?.url && new URL(S.me.url).host;
    const m = mine && u.host === mine ? u.pathname.match(/^\/archives\/([A-Z0-9]+)\/p(\d{11,})$/) : null;
    return m ? { channel: m[1], ts: m[2].slice(0, -6) + "." + m[2].slice(-6), threadTs: u.searchParams.get("thread_ts") } : null;
  } catch { return null; }
}
async function copyText(text, done = "Copied") {
  try { await navigator.clipboard.writeText(text); }
  catch {                                              // older WebViews: a temporary textarea
    const t = document.createElement("textarea");
    t.value = text; t.style.cssText = "position:fixed;opacity:0"; document.body.append(t); t.select();
    const ok = document.execCommand("copy"); t.remove();
    if (!ok) return toast("Couldn't copy to the clipboard");
  }
  toast(done);
}
const copyLink = (v, m) => { const l = messageLink(v.channel, m); l ? copyText(l, "Link to message copied") : toast("Couldn't build the link"); };

// Right-click a message: the things you'd otherwise have to hunt for. Selected text, links and images keep the normal menu.
function messageMenu(e, v) {
  if (!v || window.getSelection()?.toString() || e.target.closest("a, img, textarea, input, button")) return;
  const row = e.target.closest(".msg"), m = row && v.map.get(row.dataset.ts);
  if (!m) return;
  e.preventDefault();
  const own = m.user === S.me.user_id, at = { getBoundingClientRect: () => ({ left: e.clientX, top: e.clientY, bottom: e.clientY, right: e.clientX }) };
  showMenu(e.clientX, e.clientY, [
    { label: "Copy link to message", fn: () => copyLink(v, m) },
    { label: "Copy text", fn: () => copyText(plainJs(m.text || ""), "Text copied") },
    { sep: true },
    { label: "Add reaction…", fn: () => pickEmoji(at, (n) => toggle(v.channel, m.ts, n)) },
    ...(v.thread ? [] : [{ label: "Reply in thread", fn: () => openThread(m) }]),
    ...(own ? [{ sep: true }, ...(m.subtype ? [] : [{ label: "Edit", fn: () => startEdit(v, m) }]), { label: "Delete", fn: () => askDelete(v, m) }] : []),
  ]);
}
$("messages").addEventListener("contextmenu", (e) => messageMenu(e, mainView()));
$("thread-msgs").addEventListener("contextmenu", (e) => messageMenu(e, threadView()));

function flash(el) {
  el.scrollIntoView({ block: "center" });
  el.classList.add("flash");
  setTimeout(() => el.classList.remove("flash"), 2500);
}

// ---------- search (Slack's own search.messages, so its operators work) ----------
const SR = { query: "", busy: false };
const MARK = (h) => h.replace(/\uE000/g, "<mark>").replace(/\uE001/g, "</mark>");   // Slack wraps matches in private-use markers

function openSearch(prefill) {
  $("search").hidden = false;
  document.querySelector("main").classList.add("searching");
  const q = $("search-q");
  if (prefill != null) q.value = prefill;
  q.focus(); q.select();
}
function closeSearch() {
  $("search").hidden = true;
  document.querySelector("main").classList.remove("searching");
}

function hitEl(h) {
  const d = document.createElement("div");
  d.className = "hit";
  const when = new Date(parseFloat(h.ts) * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });
  const who = esc(S.names[h.user] || h.username || h.user || "app");
  d.innerHTML = `<div class="hit-head"><span class="hit-chan">${esc((h.is_dm ? "" : "#") + h.channel_label)}</span><span class="who">${who}</span><span class="ts">${esc(when)}</span>`
    + (h.thread_ts ? '<span class="ts">· reply in thread</span>' : "")
    + (h.known ? "" : '<span class="ts">· not a member — opens in your browser</span>')
    + `</div><div class="body">${MARK(render(h.text || ""))}</div>`;
  d.onclick = () => (h.known ? jumpToMessage(h.channel_id, h.ts, h.thread_ts) : openExternal(h.permalink));
  return d;
}

async function runSearch(page = 1) {
  const q = page === 1 ? $("search-q").value.trim() : SR.query;
  if (!q || SR.busy) return;
  SR.busy = true;
  const list = $("search-results"), meta = $("search-meta");
  if (page === 1) { list.textContent = ""; meta.textContent = "Searching…"; $("search-more").hidden = true; }
  try {
    const r = await invoke("search", { query: q, page, sort: $("search-sort").value });
    SR.query = q;
    const frag = document.createDocumentFragment();
    for (const h of r.hits) frag.append(hitEl(h));
    list.append(frag);
    meta.textContent = r.total ? `${r.total.toLocaleString()} result${r.total === 1 ? "" : "s"}` : "No messages found.";
    $("search-more").hidden = r.page >= r.pages;
    $("search-more").dataset.page = r.page + 1;
  } catch (e) {
    meta.textContent = /missing_scope|not_allowed_token_type/.test(String(e))
      ? "Search needs the search:read permission. Re-create the Slack app from slack/manifest.yaml (or add the scope) and re-install it."
      : "Search failed: " + e;
  } finally { SR.busy = false; }
}

async function jumpToMessage(channel, ts, threadTs) {
  const c = S.chans.find((x) => x.id === channel);
  if (!c) return toast("You're not a member of that conversation");
  closeSearch();
  $("filter").value = "";
  const reply = threadTs && threadTs !== ts;
  await open(c, reply ? threadTs : ts);           // for a reply, show its parent then open the thread
  if (reply) {
    await openThread({ ts: threadTs, thread_ts: threadTs });
    const el = $("thread-msgs").querySelector(`[data-ts="${ts}"]`);
    el ? flash(el) : toast("Couldn't find that reply in the thread");
  }
}

$("open-search").onclick = () => openSearch();
$("search-close").onclick = closeSearch;
$("search-form").addEventListener("submit", (e) => { e.preventDefault(); runSearch(1); });
$("search-more").onclick = () => runSearch(Number($("search-more").dataset.page) || 2);
document.addEventListener("keydown", (e) => {   // Esc closes search wherever focus is (dialogs and menus handle their own Esc)
  if (e.key === "Escape" && !$("search").hidden && $("ctx").hidden && !document.querySelector("dialog[open]")) closeSearch();
});
$("to-latest").onclick = () => { const c = S.chans.find((x) => x.id === S.current); if (c) open(c); };
document.addEventListener("keydown", (e) => { if (e.ctrlKey && e.key.toLowerCase() === "g") { e.preventDefault(); openSearch(); } });

// ---------- edit history (what Brisk saw; Slack doesn't expose past versions to apps) ----------
function plainJs(t) {
  return String(t)
    .replace(/<@([UW][A-Z0-9]+)(?:\|[^>]*)?>/g, (_, id) => "@" + (S.names[id] || id))
    .replace(/<!(channel|here|everyone)>/g, "@$1")
    .replace(/<#C[A-Z0-9]+\|([^>]+)>/g, "#$1")
    .replace(/<(https?:\/\/[^|>]+)\|([^>]+)>/g, "$2")
    .replace(/<(https?:\/\/[^>]+)>/g, "$1")
    .replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&");
}

// Word-level diff (LCS): removed words struck through, added words highlighted.
function diffHtml(a, b) {
  const x = a.split(/(\s+)/), y = b.split(/(\s+)/), n = x.length, m = y.length;
  if (n * m > 90000) return esc(b);                 // too big to diff cheaply: show the new text as is
  const L = Array.from({ length: n + 1 }, () => new Uint16Array(m + 1));
  for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--) L[i][j] = x[i] === y[j] ? L[i + 1][j + 1] + 1 : Math.max(L[i + 1][j], L[i][j + 1]);
  let i = 0, j = 0, out = "";
  while (i < n && j < m) {
    if (x[i] === y[j]) { out += esc(x[i]); i++; j++; }
    else if (L[i + 1][j] >= L[i][j + 1]) out += `<del>${esc(x[i++])}</del>`;
    else out += `<ins>${esc(y[j++])}</ins>`;
  }
  while (i < n) out += `<del>${esc(x[i++])}</del>`;
  while (j < m) out += `<ins>${esc(y[j++])}</ins>`;
  return out;
}

async function showHistory(channel, m) {
  let versions;
  try { versions = await invoke("edit_history", { channel, ts: m.ts }); }
  catch (e) { return toast("Couldn't load edit history: " + e); }
  versions = versions || [];
  const when = (ts) => (ts ? new Date(parseFloat(ts) * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" }) : "");
  const items = versions.map((v, i) => ({ label: i === 0 && v.at === m.ts ? "Original" : "Earlier version", at: v.at, text: plainJs(v.text) }));
  items.push({ label: "Current", at: m.edited?.ts, text: plainJs(m.text || "") });
  const list = $("history-list");
  list.textContent = "";
  for (let i = items.length - 1; i >= 0; i--) {            // newest first, each compared with the version before it
    const it = items[i], box = document.createElement("div");
    box.className = "ver";
    box.innerHTML = `<div class="ver-head"><b>${it.label}</b> <span class="ts">${esc(when(it.at))}</span></div><div class="body">${i > 0 ? diffHtml(items[i - 1].text, it.text) : esc(it.text)}</div>`;
    list.append(box);
  }
  $("history-note").hidden = versions.length > 0;
  $("history").showModal();
}

// ---------- live connection + notification diagnostics ----------
const agoText = (sec) => { const d = Math.max(0, Math.round(Date.now() / 1000 - sec)); return d < 60 ? `${d}s` : d < 3600 ? `${Math.round(d / 60)} min` : `${Math.round(d / 3600)} h`; };
function rtReason(e) {
  if (!e) return "";
  if (/invalid_auth|not_authed|token_revoked|account_inactive|invalid_token/.test(e)) return "Slack rejected the app-level token. Sign out and enter it again.";
  if (/missing_scope|not_allowed/.test(e)) return "The app-level token needs the connections:write scope.";
  if (/dns|connect|timed out|http|network|tls|handshake/i.test(e)) return "Check your internet connection (or a firewall/VPN blocking Slack).";
  return e;
}
function rtInfo(rt) {
  switch (rt.state) {
    case "connected": return ["ok", "Live connection to Slack is working" + (rt.last_event ? `. Last message received ${agoText(rt.last_event)} ago.` : ". Waiting for the first message.")];
    case "connecting": return ["warn", "Connecting to Slack…"];
    case "retrying": return ["warn", "The live connection dropped, reconnecting. " + rtReason(rt.error)];
    default: return ["bad", "Can't reach Slack's live feed. " + rtReason(rt.error)];
  }
}
let bannerTimer;
function drawConn() {
  const [cls, text] = rtInfo(S.rt), c = $("conn"), b = $("banner");
  c.className = "conn " + cls; c.title = text;
  clearTimeout(bannerTimer);
  const show = () => { b.hidden = false; b.className = cls === "bad" ? "" : "warn"; b.textContent = "Not receiving live updates. " + text + " New messages and notifications are paused until it reconnects."; };
  if (S.rt.state === "connected") b.hidden = true;
  else if (S.rt.state === "connecting") bannerTimer = setTimeout(show, 12000);   // a normal start takes a second or two
  else show();
}
listen("realtime-status", ({ payload }) => { S.rt = payload; drawConn(); });
let lastNotifyFail = 0;
listen("notify-failed", ({ payload }) => {
  if (Date.now() - lastNotifyFail < 300000) return;   // once in a while is enough
  lastNotifyFail = Date.now();
  toast("Windows wouldn't show a notification: " + payload + " (Settings > Notifications has a test button)", 9000);
});

async function drawNotifications() {
  const rt = await invoke("realtime_status").catch(() => S.rt);
  S.rt = rt || S.rt; drawConn();
  const [cls, text] = rtInfo(S.rt);
  $("rt-line").innerHTML = `<span class="conn ${cls}"></span><span>${esc(text)}</span>`;
  const log = (await invoke("notification_log").catch(() => [])) || [];
  const box = $("notif-log"); box.textContent = "";
  if (!log.length) { box.textContent = "Nothing has arrived yet. Messages show up here with the reason each one did or didn't notify."; return; }
  for (const e of log) {
    const row = document.createElement("div");
    row.innerHTML = `<span class="${e.shown ? "ok" : ""}">${new Date(e.at * 1000).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}</span><span>${esc(e.who)} in ${esc(e.place)}<small>${e.shown ? "Notification shown" : esc(e.outcome)}</small></span>`;
    box.append(row);
  }
}
$("notif-test").onclick = async () => {
  const r = $("notif-result");
  r.textContent = "Sending…";
  try { r.textContent = `Sent (${await invoke("test_notification")}). If nothing appeared on screen, check Do not disturb / Focus assist and the Brisk switch in Windows notification settings.`; }
  catch (e) { r.textContent = `Windows didn't accept it: ${e}. Open Windows notification settings below and check that Brisk is allowed.`; }
};
$("notif-open").onclick = () => invoke("open_notification_settings");

// ---------- keyword alerts + do-not-disturb (local to Brisk) ----------
const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

async function saveSettings(mutate) {
  const next = structuredClone(S.settings);
  mutate(next);
  try { S.settings = await invoke("save_settings", { settings: next }); }
  catch (e) { toast("Couldn't save settings: " + e); }
  drawSettings();
}

function drawSettings() {
  const { keywords, dnd: d } = S.settings;
  const list = $("kw-list"); list.textContent = "";
  for (const k of keywords) {
    const chip = document.createElement("span");
    chip.className = "chip2"; chip.textContent = k;
    const x = btn("✕", "Remove", () => saveSettings((s) => { s.keywords = s.keywords.filter((y) => y !== k); }));
    chip.append(x); list.append(chip);
  }
  $("kw-empty").hidden = keywords.length > 0;
  $("dnd-enabled").checked = d.enabled;
  $("dnd-start").value = d.start; $("dnd-end").value = d.end;
  $("dnd-dms").checked = d.allow_dms;
  $("dnd-fields").classList.toggle("off", !d.enabled);
  const days = $("dnd-days"); days.textContent = "";
  "SMTWTFS".split("").forEach((l, i) => {
    const b = btn(l, DAYS[i], () => saveSettings((s) => { const a = s.dnd.days; s.dnd.days = a.includes(i) ? a.filter((x) => x !== i) : [...a, i]; }));
    b.classList.add("day"); if (d.days.includes(i)) b.classList.add("on");
    days.append(b);
  });
}

function openSettings() { drawSettings(); drawGeneral(); drawNotifications(); $("settings").showModal(); }
$("open-settings").onclick = openSettings;
$("kw-add").onclick = addKeywords;
$("kw-input").addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); addKeywords(); } });
function addKeywords() {
  const add = $("kw-input").value.split(",").map((x) => x.trim()).filter(Boolean);
  if (!add.length) return;
  $("kw-input").value = "";
  saveSettings((s) => { s.keywords.push(...add); });
}
$("dnd-enabled").onchange = (e) => saveSettings((s) => { s.dnd.enabled = e.target.checked; });
$("dnd-dms").onchange = (e) => saveSettings((s) => { s.dnd.allow_dms = e.target.checked; });
$("dnd-start").onchange = (e) => e.target.value && saveSettings((s) => { s.dnd.start = e.target.value; });
$("dnd-end").onchange = (e) => e.target.value && saveSettings((s) => { s.dnd.end = e.target.value; });

const nowSec = () => Math.floor(Date.now() / 1000);
function fmtWhen(sec) {
  const d = new Date(sec * 1000), t = d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  return d.toDateString() === new Date().toDateString() ? t : `${d.toLocaleDateString([], { weekday: "short" })} ${t}`;
}

async function snooze(until) {
  await saveSettings((s) => { s.dnd.snooze_until = until; });
  toast(until ? "Notifications paused until " + fmtWhen(until) : "Notifications resumed");
}

$("dnd").onclick = () => {
  const r = $("dnd").getBoundingClientRect(), snoozing = S.settings.dnd.snooze_until > nowSec();
  const morning = new Date(); if (morning.getHours() >= 9) morning.setDate(morning.getDate() + 1); morning.setHours(9, 0, 0, 0);
  const items = [30, 60, 120].map((m) => ({ label: `⏸ Pause for ${m < 60 ? m + " minutes" : m / 60 + (m === 60 ? " hour" : " hours")}`, fn: () => snooze(nowSec() + m * 60) }));
  items.push({ label: `⏸ Pause until ${morning.getDate() === new Date().getDate() ? "" : "tomorrow "}9:00 AM`, fn: () => snooze(Math.floor(morning / 1000)) });
  if (snoozing) items.push({ label: `▶ Resume notifications (paused until ${fmtWhen(S.settings.dnd.snooze_until)})`, fn: () => snooze(null) });
  else if (S.dnd.active) items.push({ label: "🌙 Scheduled do not disturb is on — change…", fn: openSettings });
  items.push({ label: "⚙ Settings…", fn: openSettings });
  showMenu(r.left, r.bottom + 4, items);
};

function drawDnd() {
  const b = $("dnd"), snoozing = S.dnd.snooze_until > nowSec();
  b.classList.toggle("on", S.dnd.active);
  b.title = !S.dnd.active ? "Pause notifications"
    : snoozing ? `Paused until ${fmtWhen(S.dnd.snooze_until)}` : "Do not disturb (scheduled)";
}
listen("dnd-state", ({ payload }) => { S.dnd = payload; drawDnd(); });

// ---------- toast ----------
let toastTimer;
function toast(msg, ms = 3500, action) {
  const t = $("toast");
  t.textContent = msg; t.hidden = false;
  if (action) { const b = btn(action.label, "", () => { t.hidden = true; action.fn(); }); t.append(b); }
  clearTimeout(toastTimer);
  if (ms) toastTimer = setTimeout(() => (t.hidden = true), ms);
}

// ---------- first-run onboarding ----------
const OB = { step: 0 };
const TOKEN_KINDS = { app: { prefix: "xapp-", label: "app-level token" }, user: { prefix: "xoxp-", label: "user token" } };

function obShow(step) {
  OB.step = step;
  document.querySelectorAll(".ob-step").forEach((el) => (el.hidden = Number(el.dataset.step) !== step));
  document.querySelectorAll(".ob-steps li").forEach((li) => {
    const i = Number(li.dataset.dot);
    li.className = i === step ? "now" : i < step ? "past" : "";
  });
  if (step === 2) $("tok-app").focus();
}

function showOnboarding(step = 0, banner = "", canRetry = false) {
  $("main").hidden = true;
  $("onboard").hidden = false;
  $("ob-banner").hidden = !banner;
  $("ob-banner").textContent = banner;
  $("ob-retry").hidden = !canRetry;
  obShow(step);
}

// Turns Rust/Slack error strings into something a person can act on.
function friendlyError(e) {
  const m = String(e), code = (m.match(/slack api error: (\w+)/) || [])[1];
  const which = m.startsWith("app token") ? "The app-level token" : m.startsWith("user token") ? "The user token" : "A token";
  if (["invalid_auth", "not_authed", "token_revoked", "token_expired", "invalid_token", "account_inactive"].includes(code))
    return `${which} wasn't accepted by Slack. Make sure you copied the whole token, with no spaces, from the right place.`;
  if (code === "not_allowed_token_type")
    return "One of those is the wrong kind of token. The first box takes the app-level token (xapp-…), the second the User OAuth Token (xoxp-…).";
  if (code === "missing_scope")
    return "Slack says a permission is missing. Check the app-level token has the connections:write scope, then reinstall the app to your workspace.";
  if (/ratelimited|rate limited/i.test(m)) return "Slack asked Brisk to slow down. Wait a minute and try again.";
  if (/^http:|error sending request|dns|timed out|connect/i.test(m)) return "Brisk couldn't reach Slack. Check your internet connection and try again.";
  return m;
}

// Catches the usual copy/paste mix-ups before bothering Slack.
function tokenProblem(kind, v) {
  v = v.trim();
  if (!v) return "";
  const { prefix, label } = TOKEN_KINDS[kind];
  if (v.startsWith(prefix)) return "";
  if (v.startsWith("xoxb-")) return "That's a bot token (xoxb-). Use the " + (kind === "user" ? "User OAuth Token" : "app-level token") + " instead.";
  if (v.startsWith("xapp-") || v.startsWith("xoxp-")) return `That looks like the ${v.startsWith("xapp-") ? "app-level" : "user"} token. Paste it in the other box.`;
  return `The ${label} should start with ${prefix}`;
}

function obValidate() {
  let ok = true;
  for (const [kind, id, card] of [["app", "tok-app", "ob-app-card"], ["user", "tok-user", "ob-user-card"]]) {
    const v = $(id).value.trim(), problem = tokenProblem(kind, v), good = v.startsWith(TOKEN_KINDS[kind].prefix);
    const el = $(card);
    el.classList.toggle("good", good);
    el.classList.remove("bad");
    el.querySelector(".okmark").hidden = !good;
    const hint = el.querySelector(".ob-hint");
    hint.hidden = !problem; hint.textContent = problem;
    ok = ok && good;
  }
  $("ob-connect").disabled = !ok;
  $("ob-error").textContent = "";
}

document.querySelectorAll("[data-go]").forEach((b) => (b.onclick = () => obShow(Number(b.dataset.go))));
document.querySelectorAll("[data-eye]").forEach((b) => (b.onclick = () => { const i = $(b.dataset.eye); i.type = i.type === "password" ? "text" : "password"; }));
$("tok-app").addEventListener("input", obValidate);
$("tok-user").addEventListener("input", obValidate);

// One click: Slack's "create app from manifest" page, pre-filled with Brisk's manifest.
$("ob-open-slack").onclick = () => openExternal("https://api.slack.com/apps?new_app=1&manifest_yaml=" + encodeURIComponent(window.BRISK_MANIFEST));
$("ob-copy").onclick = async () => {
  try { await navigator.clipboard.writeText(window.BRISK_MANIFEST); toast("App manifest copied"); }
  catch {
    const t = document.createElement("textarea");           // older WebViews: fall back to a temporary textarea
    t.value = window.BRISK_MANIFEST; document.body.append(t); t.select();
    const ok = document.execCommand("copy"); t.remove();
    toast(ok ? "App manifest copied" : "Couldn't copy. Use the Create button instead.");
  }
};

$("ob-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const btn = $("ob-connect"), err = $("ob-error");
  btn.disabled = true; btn.textContent = "Checking with Slack…"; err.textContent = "";
  try {
    await invoke("save_tokens", { user: $("tok-user").value, app: $("tok-app").value });
    $("tok-user").value = $("tok-app").value = "";
    obValidate();
    await start({ fresh: true });
  } catch (e2) {
    err.textContent = friendlyError(e2);
    const m = String(e2);
    $(m.startsWith("app token") ? "ob-app-card" : m.startsWith("user token") ? "ob-user-card" : "ob-app-card").classList.add("bad");
  } finally { btn.textContent = "Connect"; obValidate_keepError(); }
});
function obValidate_keepError() {   // re-enable the button without wiping the error message
  const msg = $("ob-error").textContent, bad = [...document.querySelectorAll(".ob-token.bad")];
  obValidate(); $("ob-error").textContent = msg; bad.forEach((el) => el.classList.add("bad"));
}

$("ob-retry").onclick = () => { $("ob-retry").hidden = true; start(); };

$("ob-finish").onclick = async () => {
  try { await invoke("set_autostart", { enabled: $("ob-autostart").checked }); }
  catch (e) { toast("Couldn't set start with Windows: " + e, 6000); }
  S.muted = !$("ob-notify").checked;
  localStorage.setItem("muted", S.muted ? "1" : "0");
  invoke("set_muted", { muted: S.muted });
  drawMute();
  $("onboard").hidden = true; $("main").hidden = false;
};

// ---------- settings: general ----------
$("set-signout").onclick = async () => { await invoke("sign_out"); location.reload(); };
$("set-autostart").onchange = async (e) => {
  try { await invoke("set_autostart", { enabled: e.target.checked }); }
  catch (err) { e.target.checked = !e.target.checked; toast("Couldn't change that: " + err, 6000); }
};
$("set-presence").onchange = (e) => {
  S.presenceOn = e.target.checked;
  try { localStorage.setItem("brisk.presence", S.presenceOn ? "1" : "0"); } catch {}
  invoke("set_presence_enabled", { enabled: S.presenceOn }).catch(() => {});
  if (!S.presenceOn) S.presence = {}; else resetPresenceTracking();
  drawChannels(); drawChanPresence();
};
async function drawGeneral() {
  $("set-presence").checked = S.presenceOn;
  $("set-autostart").checked = !!(await invoke("get_autostart").catch(() => false));
  const v = await window.__TAURI__.app?.getVersion?.().catch(() => "");
  $("about-version").textContent = v ? "v" + v : "";
}

// ---------- startup ----------
async function start({ fresh = false } = {}) {
  try { S.me = await invoke("connect"); }
  catch (e) {
    const saved = await invoke("has_tokens").catch(() => false);
    return showOnboarding(2, saved ? "Brisk couldn't connect: " + friendlyError(e) : "", saved);
  }
  $("team").textContent = S.me.team;
  drawMute();
  invoke("set_muted", { muted: S.muted });
  invoke("emoji_list").then((m) => { S.custom = m || {}; }).catch(() => {});   // custom emoji load in the background
  S.names = await invoke("user_names");
  S.avatars = (await invoke("user_avatars").catch(() => ({}))) || {};
  S.status = (await invoke("user_statuses").catch(() => ({}))) || {};
  invoke("set_presence_enabled", { enabled: S.presenceOn }).catch(() => {});
  loadLayout();                                    // this workspace's sidebar sections, order and sort
  invoke("realtime_status").then((rt) => { if (rt) { S.rt = rt; drawConn(); } }).catch(() => {});
  S.settings = (await invoke("get_settings")) || S.settings;
  S.mute = (await invoke("mute_modes")) || {};
  S.threads = (await invoke("unread_threads")) || [];
  S.chans = await invoke("conversations");
  drawChannels();
  syncUnread(true);
  if (fresh) {                                    // first connection: show the "you're connected" step, then the app
    $("ob-done-line").textContent = `Connected to ${S.me.team} as ${S.me.user}.`;
    obShow(3);
  } else { $("onboard").hidden = true; $("main").hidden = false; }
}

// (boot.js starts everything once every script has loaded)
