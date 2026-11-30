// Rich messages: Block Kit blocks (bots/apps), legacy attachments, and link previews (Slack delivers
// those as attachments too). Message content is untrusted, so:
//   - every string is escaped (render() / esc()) or set with textContent, never inserted as HTML;
//   - links must be http(s), images must be https, colours must be a known name or a 6-digit hex;
//   - images from Slack's own hosts load by themselves, any other host waits for a click, so a message
//     can't make this computer contact a stranger's server on its own (you can allow a site for good).
// Interactive controls (buttons that call back into the bot) only work inside Slack; link buttons work.

const IMG_TRUSTED = /(^|\.)(slack-edge\.com|slack\.com|slack-imgs\.com)$/i;
const loadAllowedHosts = () => { try { return new Set(JSON.parse(localStorage.getItem("brisk.imgHosts.v1")) || []); } catch { return new Set(); } };
const allowedHosts = loadAllowedHosts();
const saveAllowedHosts = () => { try { localStorage.setItem("brisk.imgHosts.v1", JSON.stringify([...allowedHosts])); } catch {} };

const webUrl = (u) => { try { const x = new URL(u); return x.protocol === "https:" || x.protocol === "http:" ? x.href : null; } catch { return null; } };
const unent = (s) => String(s ?? "").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&");
const emojify = (h) => h.split(/(<[^>]+>)/).map((p, i) => (i % 2 ? p : p.replace(/:([a-z0-9_+\-]+(?:::skin-tone-\d)?):/g, (m, n) => { const e = emojiHtml(n); return e.startsWith(":") ? m : e; }))).join("");
const plainHtml = (t) => emojify(esc(unent(t)));
// a Block Kit text object: {type: "mrkdwn" | "plain_text", text}
const textHtml = (t) => (!t ? "" : t.type === "mrkdwn" ? render(t.text || "") : plainHtml(t.text));
const el = (tag, cls, html) => { const e = document.createElement(tag); if (cls) e.className = cls; if (html != null) e.innerHTML = html; return e; };
const linkEl = (url, html, cls) => { const href = webUrl(url); if (!href) return el("span", cls, html); const a = el("a", cls, html); a.href = href; a.target = "_blank"; a.rel = "noopener noreferrer"; return a; };

// ---------- images ----------
function loadableImg(u, alt, cls) {
  const i = new Image();
  i.className = cls || ""; i.alt = alt || ""; i.loading = "lazy"; i.decoding = "async"; i.referrerPolicy = "no-referrer";
  if (u.hostname === "files.slack.com") { i.dataset.src = u.href; lazy.observe(i); }   // private Slack file: needs our token
  else i.src = u.href;
  i.onerror = () => i.replaceWith(el("span", "img-fail", esc(alt || "image unavailable")));
  return i;
}
function imgNode(url, { alt = "", cls = "", gate = true } = {}) {
  let u;
  try { u = new URL(url); } catch { return null; }
  if (u.protocol !== "https:") return null;
  if (IMG_TRUSTED.test(u.hostname) || allowedHosts.has(u.hostname)) return loadableImg(u, alt, cls);
  if (!gate) return null;                                    // tiny decorative icons: skip rather than nag
  const small = /thumb|icon/.test(cls);                       // a blocked thumbnail gets a compact placeholder, not a wide bar
  const wrap = el("div", "img-gate " + cls + (small ? " compact" : "")), host = esc(u.hostname);
  const once = el("button", "", small ? "Load" : `Load image from ${host}`), always = el("button", "link", small ? "Always" : "always allow this site");
  once.type = always.type = "button";
  once.title = `Load this image from ${u.hostname}`; always.title = `Always load images from ${u.hostname}`;
  once.onclick = () => wrap.replaceWith(loadableImg(u, alt, cls));
  always.onclick = () => { allowedHosts.add(u.hostname); saveAllowedHosts(); wrap.replaceWith(loadableImg(u, alt, cls)); };
  wrap.append(once, always);
  return wrap;
}

// ---------- buttons and other controls ----------
function controlEl(c) {
  if (!c) return null;
  const label = c.text?.text ?? c.placeholder?.text ?? (c.type === "button" ? "" : "Select");
  if (!label && c.type !== "button") return null;
  const b = el("button", "b-btn" + (c.style === "primary" ? " primary" : c.style === "danger" ? " danger" : ""));
  b.type = "button"; b.textContent = c.type === "button" ? label : label + " ▾";
  const url = c.type === "button" ? webUrl(c.url) : null;
  if (url) b.onclick = () => openExternal(url);
  else { b.disabled = true; b.title = "This control works inside Slack only"; }
  return b;
}

// ---------- Block Kit ----------
function blockEl(b) {
  switch (b?.type) {
    case "header": return el("div", "b-header", plainHtml(b.text?.text));
    case "divider": return el("hr", "b-div");
    case "markdown": return el("div", "b-text", render(b.text || ""));
    case "section": {
      const d = el("div", "b-section"), main = el("div", "b-main");
      if (b.text?.text) main.append(el("div", "b-text", textHtml(b.text)));
      if (b.fields?.length) { const g = el("div", "b-fields"); for (const f of b.fields) g.append(el("div", "", textHtml(f))); main.append(g); }
      d.append(main);
      const acc = b.accessory?.type === "image" ? imgNode(b.accessory.image_url, { alt: b.accessory.alt_text, cls: "b-thumb" }) : controlEl(b.accessory);
      if (acc) d.append(acc);
      return main.childNodes.length || acc ? d : null;
    }
    case "context": {
      const d = el("div", "b-context");
      for (const e of b.elements || []) {
        if (e.type === "image") { const i = imgNode(e.image_url, { alt: e.alt_text, cls: "b-ctx-img", gate: false }); if (i) d.append(i); }
        else if (e.text) d.append(el("span", "", textHtml(e)));
      }
      return d.childNodes.length ? d : null;
    }
    case "image": {
      const i = imgNode(b.image_url, { alt: b.alt_text, cls: "b-image" });
      if (!i) return null;
      const d = el("div", "b-imgwrap");
      if (b.title?.text) d.append(el("div", "b-imgtitle", plainHtml(b.title.text)));
      d.append(i);
      return d;
    }
    case "actions": {
      const d = el("div", "b-actions");
      for (const c of b.elements || []) { const x = controlEl(c); if (x) d.append(x); }
      return d.childNodes.length ? d : null;
    }
    default: return null;                                        // input, file, video, ...: not shown rather than guessed at
  }
}

// ---------- attachments and link previews ----------
const ATT_COLORS = { good: "#2eb67d", warning: "#ecb22e", danger: "#e01e5a" };
function attColor(c) {
  if (typeof c !== "string") return "";
  if (ATT_COLORS[c]) return ATT_COLORS[c];
  return /^#?[0-9a-f]{6}$/i.test(c) ? (c[0] === "#" ? c : "#" + c) : "";
}
const attText = (a, field, value) => (a.mrkdwn_in || []).includes(field) ? render(value || "") : plainHtml(value);

function attachmentEl(a) {
  if (!a || typeof a !== "object") return null;
  const d = el("div", "att" + (a.is_msg_unfurl ? " quote" : ""));
  const col = attColor(a.color);
  if (col) d.style.borderLeftColor = col;
  let shown = 0;
  const add = (node) => { if (node) { d.append(node); shown++; } };

  if (a.pretext) add(el("div", "att-pre", attText(a, "pretext", a.pretext)));
  if (a.service_name && !a.is_msg_unfurl) {
    const s = el("div", "att-service");
    const icon = a.service_icon ? imgNode(a.service_icon, { cls: "att-icon", gate: false }) : null;
    if (icon) s.append(icon);
    s.append(el("span", "", esc(unent(a.service_name))));
    add(s);
  }
  if (a.author_name) {
    const r = el("div", "att-author"), icon = a.author_icon ? imgNode(a.author_icon, { cls: "att-icon", gate: false }) : null;
    if (icon) r.append(icon);
    r.append(linkEl(a.author_link, esc(unent(a.author_name))));
    add(r);
  }
  const thumb = a.thumb_url ? imgNode(a.thumb_url, { cls: "att-thumb", alt: a.title || "" }) : null;
  if (thumb) d.prepend(thumb);                                  // floats to the right
  if (a.title) add(el("div", "att-title", "")), d.lastChild.append(linkEl(a.title_link || a.from_url, plainHtml(a.title)));
  if (a.text) {
    const long = String(a.text).length > 500, t = el("div", "att-text" + (long ? " clamp" : ""), attText(a, "text", a.text));
    add(t);
    if (long) { const more = el("button", "link att-more", "Show more"); more.type = "button"; more.onclick = () => { t.classList.toggle("clamp"); more.textContent = t.classList.contains("clamp") ? "Show more" : "Show less"; }; d.append(more); }
  }
  if (a.fields?.length) {
    const g = el("div", "att-fields");
    for (const f of a.fields) {
      const c = el("div", f.short ? "short" : "");
      c.append(el("b", "", plainHtml(f.title)), el("div", "", attText(a, "fields", f.value)));
      g.append(c);
    }
    add(g);
  }
  const big = a.image_url ? imgNode(a.image_url, { cls: "att-img", alt: a.title || "" }) : null;
  if (big) add(big);
  for (const act of a.actions || []) { const x = controlEl({ type: "button", text: { text: act.text }, url: act.url }); if (x) { let bar = d.querySelector(":scope > .b-actions"); if (!bar) { bar = el("div", "b-actions"); add(bar); } bar.append(x); } }
  if (a.footer || a.ts || a.is_msg_unfurl) {
    const f = el("div", "att-footer"), icon = a.footer_icon ? imgNode(a.footer_icon, { cls: "att-icon", gate: false }) : null;
    if (icon) f.append(icon);
    const bits = [a.footer ? esc(unent(a.footer)) : "", a.is_msg_unfurl && a.channel_name ? "Posted in #" + esc(a.channel_name) : "", a.ts ? esc(new Date(Number(a.ts) * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" })) : ""].filter(Boolean);
    if (bits.length) { f.append(el("span", "", bits.join(" · "))); add(f); }
  }
  if (!shown && !thumb) { if (a.fallback) return el("div", "att att-fallback", plainHtml(a.fallback)); return null; }
  return d;
}

// What msgEl needs: `blocks` replaces the message text (as in Slack), `attachments` goes below it.
function renderRich(m) {
  const blocks = (m.blocks || []).filter((b) => b?.type !== "rich_text");   // rich_text just repeats `text`
  let bNode = null;
  if (blocks.length) { const frag = document.createDocumentFragment(); for (const b of blocks) { const x = blockEl(b); if (x) frag.append(x); } if (frag.childNodes.length) bNode = frag; }
  const atts = (m.attachments || []).map(attachmentEl).filter(Boolean);
  let aNode = null;
  if (atts.length) {
    aNode = el("div", "atts");
    for (const a of atts.slice(0, 5)) aNode.append(a);
    if (atts.length > 5) aNode.append(el("div", "att-more-note", `+${atts.length - 5} more`));
  }
  return bNode || aNode ? { blocks: bNode, attachments: aNode } : null;
}
