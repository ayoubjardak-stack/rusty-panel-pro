// Rusty Panel Pro web app: a small single-page app with no build step. pro.js and hosting.js have the other pages.
"use strict";

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const enc = encodeURIComponent;

const state = { me: null, servers: [], timers: [], ws: null, look: { panel_name: "Rusty Panel Pro", theme: "midnight", accent: "#f0803c", corners: "round" } };

// ---------- look (theme, accent, name) ----------
function lighten(hex, amt = 0.18) {
  const n = parseInt(hex.slice(1), 16);
  const ch = (v) => Math.round(v + (255 - v) * amt);
  const r = ch(n >> 16), g = ch((n >> 8) & 255), b = ch(n & 255);
  return "#" + ((1 << 24) | (r << 16) | (g << 8) | b).toString(16).slice(1);
}
async function loadLook() { try { applyLook(await api("GET", "/appearance", undefined, { quiet401: true })); } catch {} }

// ---------- helpers ----------
async function api(method, path, body, opts = {}) {
  const init = { method, credentials: "same-origin", headers: {} };
  if (body instanceof FormData) init.body = body;
  else if (body !== undefined) { init.body = JSON.stringify(body); init.headers["Content-Type"] = "application/json"; }
  const res = await fetch("/api" + path, init);
  if (res.status === 401 && !opts.quiet401) { state.me = null; if (!location.hash.startsWith("#/login")) location.hash = "#/login"; throw new Error("Please sign in"); }
  const text = await res.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = text; }
  if (!res.ok) throw new Error((data && data.error) || res.statusText || "Request failed");
  return data;
}

function toast(msg, error = false) {
  const t = document.createElement("div");
  t.className = "toast" + (error ? " error" : "");
  t.textContent = msg;
  $("#toasts").appendChild(t);
  setTimeout(() => t.remove(), error ? 6000 : 3500);
}

async function run(fn, okMsg) {
  try { const r = await fn(); if (okMsg) toast(okMsg); return r; }
  catch (e) { toast(e.message, true); return undefined; }
}

function fmtBytes(b) {
  if (!b) return "0 B";
  const u = ["B", "KB", "MB", "GB", "TB"]; let i = 0;
  while (b >= 1024 && i < u.length - 1) { b /= 1024; i++; }
  return (i ? b.toFixed(1) : b) + " " + u[i];
}
const fmtDate = (s) => (s ? new Date(s * 1000).toLocaleString() : "");
function fmtUptime(start) {
  if (!start) return "-";
  let s = Math.max(0, Math.floor(Date.now() / 1000 - start));
  const d = Math.floor(s / 86400); s %= 86400;
  const h = Math.floor(s / 3600); s %= 3600;
  const m = Math.floor(s / 60);
  return (d ? d + "d " : "") + (h ? h + "h " : "") + m + "m";
}
const isAdmin = () => state.me && state.me.role === "admin";
const verLabel = (s) => (s.flavor === "custom" ? "custom jar" : `${s.flavor} ${s.version}`);
function syncNavDot(s) { const d = $(`.nav a[href="#/server/${s.id}"] .dot`); if (d) d.className = "dot " + s.status; }
const badge = (status) => `<span class="pill ${esc(status)}">${esc(STATUS[status] || status)}</span>`;

function every(ms, fn) { const id = setInterval(fn, ms); state.timers.push(id); }
function clearPage() {
  closeModal();
  state.timers.forEach(clearInterval); state.timers = [];
  if (state.ws) { state.ws.onclose = null; state.ws.close(); state.ws = null; }
}

function modal(html, { wide = false } = {}) {
  const root = $("#modal-root");
  root.innerHTML = `<div class="modal-back"><div class="modal ${wide ? "wide" : ""}">${html}</div></div>`;
  const back = $(".modal-back", root);
  back.addEventListener("mousedown", (e) => { if (e.target === back) closeModal(); });
  $$("[data-close]", root).forEach((b) => b.addEventListener("click", closeModal));
  return $(".modal", root);
}
function closeModal() { $("#modal-root").innerHTML = ""; }

function confirmBox(title, text, okLabel = "Confirm", danger = true) {
  return new Promise((resolve) => {
    const m = modal(`<h2>${esc(title)}</h2><p class="muted">${esc(text)}</p>
      <div class="modal-foot"><button data-close>Cancel</button><button class="${danger ? "btn-red" : "btn-primary"}" id="ok">${esc(okLabel)}</button></div>`);
    $("#ok", m).onclick = () => { closeModal(); resolve(true); };
    $$("[data-close]", m).forEach((b) => b.addEventListener("click", () => resolve(false)));
  });
}

function promptBox(title, label, value = "") {
  return new Promise((resolve) => {
    const m = modal(`<h2>${esc(title)}</h2><form><label><span>${esc(label)}</span><input id="pv" value="${esc(value)}" required></label>
      <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">OK</button></div></form>`);
    const input = $("#pv", m); input.focus(); input.select();
    $("form", m).onsubmit = (e) => { e.preventDefault(); const v = input.value; closeModal(); resolve(v); };
    $$("[data-close]", m).forEach((b) => b.addEventListener("click", () => resolve(null)));
  });
}

// ---------- routing ----------
const routes = [
  [/^#\/login$/, pageLogin],
  [/^#\/register$/, pageRegister],
  [/^#\/setup$/, pageSetup],
  [/^#\/status$/, pageStatus],
  [/^#\/?$/, () => pageDashboard()],
  [/^#\/dashboard$/, () => pageDashboard()],
  [/^#\/server\/([^/]+)(?:\/(\w+))?$/, pageServer],
  [/^#\/users$/, () => pageCustomers()],
  [/^#\/plan$/, () => pagePlan()],
  [/^#\/settings(?:\/(\w+))?$/, (tab) => pageSettings(tab)],
  [/^#\/account$/, pageAccount],
  [/^#\/audit$/, pageAudit],
  [/^#\/extensions$/, () => pageExtensions()],
  [/^#\/extension\/([a-z0-9-]+)$/, pageExtension],
];

async function router() {
  clearPage();
  const hash = location.hash || "#/";
  if (!["#/login", "#/register", "#/setup", "#/status"].includes(hash) && !state.me) {
    try {
      const s = await api("GET", "/setup", undefined, { quiet401: true });
      if (s.needs_setup) { location.hash = "#/setup"; return; }
      state.me = await api("GET", "/me", undefined, { quiet401: true });
    } catch { location.hash = "#/login"; return; }
  }
  if (state.me && state.me.disclaimer_needed && !["#/login", "#/register", "#/setup", "#/status"].includes(hash)) {
    if (!(await showDisclaimer())) return;
  }
  if (state.me && state.me.must_2fa && !["#/login", "#/register", "#/setup", "#/status"].includes(hash)) return need2fa();
  for (const [re, fn] of routes) {
    const m = hash.match(re);
    if (m) { try { await fn(...m.slice(1)); } catch (e) { toast(e.message, true); } return; }
  }
  location.hash = "#/";
}
window.addEventListener("hashchange", router);
window.addEventListener("load", async () => { await loadLook(); router(); });

// A coloured tile with an add-on's initials, for add-ons with no picture.
function phIcon(name, cls) {
  const n = String(name || "?").replace(/[^\p{L}\p{N} ]/gu, " ").trim() || "?";
  const words = n.split(/\s+/).filter((w) => !/^(the|of|and|add|on|addon|for|a)$/i.test(w));
  const letters = ((words[0] || n)[0] + (words[1] ? words[1][0] : "")).toUpperCase();
  let h = 0; for (const c of n) h = (h * 31 + c.codePointAt(0)) >>> 0;
  return `<div class="${cls}" style="--ph-h:${h % 360}">${esc(letters)}</div>`;
}

// WaterdogPE: its own settings from config.yml.
async function drawWaterdogSettings(s) {
  const box = $("#wd-settings"); if (!box) return;
  let r; try { r = await api("GET", `/servers/${s.id}/waterdog`); } catch (e) { box.innerHTML = `<h2>WaterdogPE settings</h2><div class="muted small">${esc(e.message)}</div>`; return; }
  const w = r.settings;
  box.innerHTML = `<h2>WaterdogPE settings</h2>
    <form id="wd-form"><div class="form-grid">
      <label><span><b>Server list message</b> &nbsp;the first line players see in their server list; § colour codes work</span><input name="motd" maxlength="120" value="${esc(w.motd)}"></label>
      <label><span><b>Second line</b></span><input name="sub_motd" maxlength="120" value="${esc(w.sub_motd)}"></label>
      <label><span><b>Name in the pause menu</b></span><input name="name" maxlength="60" value="${esc(w.name)}"></label>
      <label><span><b>Max players</b> &nbsp;for the whole network</span><input name="max_players" type="number" min="1" max="10000" value="${w.max_players}"></label>
    </div>
    <label class="switch-row" style="margin-top:6px"><input type="checkbox" name="online_mode" ${w.online_mode ? "checked" : ""}><span class="switch"></span>Check Xbox sign-ins (online mode)</label>
    <p class="muted small" style="margin:4px 0 10px">Leave this on. When it's off, anyone can join with any name.</p>
    <button class="btn-primary">Save</button> <span class="muted small">${r.exists ? "Saved in config.yml. Restart the proxy to use it." : "Rusty Panel Pro makes config.yml now. Restart the proxy to use it."} Other settings are in config.yml in Files.</span></form>`;
  $("#wd-form").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    if (!f.online_mode.checked && !(await confirmBox("Turn off the Xbox sign-in check?", "Anyone who can reach the proxy could join with any name, even yours. Only do this for a network that only your friends can reach.", "Turn it off", true))) return;
    const body = { motd: f.motd.value, sub_motd: f.sub_motd.value, name: f.name.value, max_players: Number(f.max_players.value) || 20, online_mode: f.online_mode.checked };
    if (await run(() => api("PUT", `/servers/${s.id}/waterdog`, body), "WaterdogPE settings saved. Restart the proxy to use them.")) drawWaterdogSettings(s);
  };
}

// WaterdogPE: config.yml itself, without its comment lines.
async function drawWaterdogFile(s) {
  const box = $("#wd-file"); if (!box) return;
  let r; try { r = await api("GET", `/servers/${s.id}/waterdog/config`); } catch (e) { box.innerHTML = `<h2>Settings file (config.yml)</h2><div class="muted small">${esc(e.message)}</div>`; return; }
  box.innerHTML = `<div class="card-head"><h2>Settings file (config.yml)</h2><div class="row"><button type="button" class="btn-sm" id="wdf-reload">Reload</button><button type="button" class="btn-primary btn-sm" id="wdf-save">Save</button></div></div>
    ${r.exists ? `<textarea id="wdf-text" class="mono" spellcheck="false" rows="22" style="width:100%;font-size:13px;line-height:1.45;tab-size:2">${esc(r.text)}</textarea>
    <p class="muted small" style="margin:8px 0 0">The # comment lines are hidden. Use spaces, not tabs. Saving keeps the old file as config.yml.bak. Restart the proxy to use your changes. Rusty Panel Pro still sets the port, the servers behind the proxy and who can use /server each time the proxy starts.</p>`
      : `<div class="muted small">WaterdogPE makes config.yml the first time the proxy starts. Start it once, then edit it here.</div>`}`;
  $("#wdf-reload").onclick = () => drawWaterdogFile(s);
  const t = $("#wdf-text");
  if (t) t.onkeydown = (e) => { if (e.key === "Tab") { e.preventDefault(); const a = t.selectionStart; t.setRangeText("  ", a, t.selectionEnd, "end"); } };
  $("#wdf-save").onclick = async () => {
    if (!t) return;
    if (await run(() => api("PUT", `/servers/${s.id}/waterdog/config`, { text: t.value }), "config.yml saved. Restart the proxy to use it.")) { drawWaterdogFile(s); drawWaterdogSettings(s); }
  };
}

// WaterdogPE: its plugins, in Config too.
async function drawProxyPlugins(s) {
  const box = $("#wd-plugins"); if (!box) return;
  const r = await api("GET", `/servers/${s.id}/addons/installed`);
  box.innerHTML = `<div class="card-head"><h2>Plugins</h2><div class="row">
      <button type="button" class="btn-sm" id="wdp-find">Find plugins</button>
      <label class="btn btn-sm btn-primary" style="margin:0">Upload .jar<input type="file" id="wdp-up" multiple hidden accept=".jar"></label></div></div>
    ${r.items.length ? `<div class="addon-list">${r.items.map((i) => `<div class="addon-row">${phIcon(i.name, "addon-icon ph")}<div class="addon-main"><div class="addon-name">${esc(i.name)}</div><div class="addon-desc mono">${esc(i.file)}</div></div><button type="button" class="btn-sm btn-quiet" data-wdrm="${esc(i.id)}" data-name="${esc(i.name)}">Remove</button></div>`).join("")}</div>`
      : `<div class="empty">No plugins yet. Find WaterdogPE plugins on CloudburstMC, then upload the .jar here.</div>`}
    <p class="muted small" style="margin:8px 0 0">Plugins are in the plugins folder. Restart the proxy after adding or removing one. Each plugin's own settings are in plugins/its name/config.yml in Files.</p>`;
  $("#wdp-find").onclick = () => { sessionStorage.setItem("addonView", "browse"); location.hash = `#/server/${s.id}/addons`; };
  $("#wdp-up").onchange = async (e) => { const fd = new FormData(); for (const file of e.target.files) fd.append("file", file, file.name); await run(() => api("POST", `/servers/${s.id}/addons/upload`, fd), "Uploaded. Restart the proxy to load it."); drawProxyPlugins(s); };
  $$("[data-wdrm]").forEach((b) => (b.onclick = async () => { if (await confirmBox("Remove " + b.dataset.name + "?", "It's taken off the proxy. Restart the proxy afterwards.", "Remove")) { await run(() => api("POST", `/servers/${s.id}/addons/remove`, { ids: [b.dataset.wdrm] }), "Removed"); drawProxyPlugins(s); } }));
}

// Bedrock servers written in PHP, with PocketMine plugins and Java-like commands.
const isPhp = (s) => ["betteraltay", "pocketmine"].includes(s.flavor);

// WaterdogPE: which Bedrock servers are behind the proxy, and who may use /server.
async function drawProxyOptions(s) {
  const box = $("#proxy-opts"); if (!box) return;
  const vel = s.flavor === "velocity";
  const [servers, flavors] = await Promise.all([api("GET", "/servers"), api("GET", "/flavors")]);
  const all = servers.filter((x) => (vel ? x.edition === "java" && flavors.behind_velocity.includes(x.flavor) : x.edition === "bedrock"));
  const picked = (s.proxy_servers || []).filter((id) => all.some((x) => x.id === id));
  const order = [...picked, ...all.filter((x) => !picked.includes(x.id)).map((x) => x.id)];
  const byId = Object.fromEntries(all.map((x) => [x.id, x]));
  box.innerHTML = `<h2>Servers behind this proxy</h2>
    <p class="muted small" style="margin:0 0 10px">Tick the ${vel ? "Paper, Purpur, Leaf or Folia" : "Bedrock"} servers players can reach through this proxy. Players join the first one (your lobby), and move with <span class="mono">/server name</span>. Use the arrows to change the order.</p>
    ${all.length ? `<div class="addon-list" id="px-list">${order.map((id, i) => { const x = byId[id]; return `<label class="addon-row" data-id="${esc(id)}">
      <input type="checkbox" class="sel" ${picked.includes(id) ? "checked" : ""}>
      ${phIcon(x.name, "addon-icon ph")}
      <div class="addon-main"><div class="addon-name">${esc(x.name)} <span class="muted small mono">/server ${esc(proxyName(x.name))}</span></div>
        <div class="addon-desc">${esc(x.flavor_label)}, port ${x.port}</div></div>
      <button type="button" class="btn-sm btn-quiet" data-up title="Move up">&#8593;</button><button type="button" class="btn-sm btn-quiet" data-down title="Move down">&#8595;</button></label>`; }).join("")}</div>`
      : `<div class="empty">${vel ? "No servers for it yet. Make a Paper server first." : "No Bedrock servers yet. Make a Bedrock, PocketMine or BetterAltay server first."}</div>`}
    ${vel ? `<p class="muted small" style="margin:10px 0">Rusty Panel Pro writes these servers in velocity.toml when the proxy starts, and connects them safely (Velocity's modern forwarding): the proxy checks Minecraft accounts, and the servers behind it only let players in who came through it. When you untick a server, it goes back to checking accounts itself at its next start.</p>` : `
    <label class="switch-row" style="margin-top:12px"><input type="checkbox" id="px-all" ${s.proxy_everyone_server ? "checked" : ""}><span class="switch"></span>Everyone can use /server to switch</label>
    <label style="display:block;margin-top:10px"><span><b>These players can always use /server</b> &nbsp;one name per line, spaces are fine. They can also see who's on with /wdlist.</span>
      <textarea id="px-players" rows="3" class="mono" placeholder="Ayoub Mcraft" style="width:100%;margin-top:4px">${esc((s.proxy_server_players || []).join("\n"))}</textarea></label>
    <p class="muted small" style="margin:6px 0 10px">Behind the proxy, the proxy checks Xbox sign-ins, so Rusty Panel Pro turns that check off on the servers you tick, at their next start, and back on if you untick them. Players should join through the proxy only, so don't forward those servers' own ports on your router.</p>`}
    <button class="btn-primary" id="px-save">Save</button> <span class="muted small">Restart the proxy and the servers you changed afterwards.</span>`;
  const list = $("#px-list");
  if (list) {
    list.onclick = (e) => {
      const b = e.target.closest("[data-up],[data-down]"); if (!b) return;
      e.preventDefault();
      const row = b.closest(".addon-row");
      if (b.hasAttribute("data-up") && row.previousElementSibling) row.parentNode.insertBefore(row, row.previousElementSibling);
      if (b.hasAttribute("data-down") && row.nextElementSibling) row.parentNode.insertBefore(row.nextElementSibling, row);
    };
  }
  $("#px-save").onclick = async () => {
    const ids = list ? [...list.querySelectorAll(".addon-row")].filter((r) => r.querySelector(".sel").checked).map((r) => r.dataset.id) : [];
    const r = await run(() => api("PUT", `/servers/${s.id}`, vel ? { proxy_servers: ids } : { proxy_servers: ids, proxy_everyone_server: $("#px-all").checked, proxy_server_players: $("#px-players").value.split("\n").map((x) => x.trim()).filter(Boolean) }), "Saved. Restart the proxy to use it.");
    if (r) { Object.assign(s, r); drawProxyOptions(s); }
  };
}

// The name WaterdogPE knows a server by, as Rusty Panel Pro writes it in config.yml.
function proxyName(name) {
  const out = String(name || "").trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "");
  return out || "server";
}

// Bedrock world options: Beta APIs, which can only be turned on.
async function drawWorldOptions(s) {
  const box = $("#world-opts"); if (!box) return;
  let b; try { b = await api("GET", `/servers/${s.id}/beta-apis`); } catch (e) { box.innerHTML = `<h2>World options</h2><div class="muted small">${esc(e.message)}</div>`; return; }
  const state = b.on
    ? (b.pending ? `<span class="tag">Waiting</span> It turns on once the world exists: start the server, stop it, then start it again.` : `<span class="tag">On</span> This world uses Beta APIs. It can't be turned off.`)
    : `Off.`;
  box.innerHTML = `<h2>World options</h2>
    <label class="switch-row"><input type="checkbox" id="beta-apis" ${b.on ? "checked disabled" : ""}><span class="switch"></span><b>Beta APIs</b></label>
    <p class="muted small" style="margin:6px 0 4px">Lets add-ons use Minecraft's beta script features (the Beta APIs experiment). Many script add-ons need it.</p>
    <p class="small" style="margin:0">${state}</p>
    ${b.on ? "" : `<p class="muted small" style="margin:6px 0 0">One way only: once it's on, it can't be turned off, like in Minecraft itself. Rusty Panel Pro keeps a copy of the old world settings as level.dat.before-beta.</p>`}`;
  const cb = $("#beta-apis"); if (!cb || b.on) return;
  cb.onchange = async () => {
    cb.checked = false;
    if (!(await confirmBox("Turn on Beta APIs for this world?", "This can't be undone. The world will always use Beta APIs, and Rusty Panel Pro won't let you turn it off again. Make a backup first if you're not sure.", "Turn on for good", true))) return;
    if (await run(() => api("POST", `/servers/${s.id}/beta-apis`), "Beta APIs is on")) drawWorldOptions(s);
  };
}

// ---------- version and copyright ----------
async function loadVersion(refresh) {
  if (state.version && !refresh) return state.version;
  try { state.version = await api("GET", "/version" + (refresh ? "?refresh=true" : "")); } catch { /* signed out or offline */ }
  return state.version;
}
// ---------- first-time disclaimer ----------
// Shown once to each user, before anything else, until they accept it.
function showDisclaimer() {
  return new Promise((resolve) => {
    const box = document.createElement("div");
    box.className = "disclaimer-back";
    box.innerHTML = `<div class="disclaimer" role="dialog" aria-modal="true" aria-labelledby="dis-title">
      <h2 id="dis-title">Disclaimer: please read before you start</h2>
      <p>Please read this once. Rusty Panel Pro shows it to each user the first time they sign in.</p>
      <ul>
        <li><b>Not an official product of any game.</b> Rusty Panel Pro isn't made, approved or supported by Mojang, Microsoft, Facepunch, Pocketpair or Valve. The games' names belong to their owners.</li>
        <li><b>This is a beta.</b> Things can still change or break.</li>
        <li><b>The Minecraft EULA applies.</b> Running a Minecraft server means you agree to the <a href="https://aka.ms/MinecraftEULA" target="_blank" rel="noopener">Minecraft End User License Agreement</a> and Mojang's server rules.</li>
        <li><b>Use it at your own risk.</b> Rusty Panel Pro is free, open source software under the GNU General Public License version 3 (GPLv3), given "as is", with no warranty of any kind. Its source code is on <a href="https://github.com/ayoubjardak-stack/rusty-panel-pro" target="_blank" rel="noopener">GitHub</a>.</li>
        <li><b>The author isn't responsible for anything that happens.</b> That includes lost or broken worlds, lost data or backups, crashes, downtime, hacked servers, damage to your computer, or any other loss, however it happens. You are responsible for your servers and what happens on them.</li>
        <li><b>Back up often.</b> Make backups in the Backups tab and keep copies somewhere else, before updates and big changes.</li>
        <li><b>Add-ons and extensions come from other people.</b> Plugins, mods, games and extensions from a store or a file are made by third parties. Only install what you trust.</li>
        <li><b>Keep the panel safe.</b> Use a strong password, turn on two-factor sign-in in My account, and don't open the panel's port to the internet unless you need to.</li>
      </ul>
      <p class="muted small">© 2026 Ayoub Jardak</p>
      <div class="modal-foot"><button type="button" id="dis-out">Sign out</button><button type="button" class="btn-primary" id="dis-ok">I understand and accept</button></div>
    </div>`;
    document.body.appendChild(box);
    $("#dis-ok").focus();
    $("#dis-ok").onclick = async () => {
      $("#dis-ok").disabled = true;
      try { state.me = await api("POST", "/me/disclaimer"); box.remove(); resolve(true); }
      catch (e) { toast(e.message, true); $("#dis-ok").disabled = false; }
    };
    $("#dis-out").onclick = async () => {
      try { await api("POST", "/logout"); } catch {}
      state.me = null; box.remove(); resolve(false); location.hash = "#/login";
    };
  });
}

// ---------- login and setup ----------
// kind: "in" to sign in, "new" for somebody's own account, "first" for the panel's first admin.
function authPage(kind, title, sub, button, submit) {
  const r = state.look.register || {}, mail = r.gmail_only ? "Gmail" : "email", at = (r.domains || []), plans = r.plans || [];
  const links = kind === "in" ? `${r.on ? `<div class="or"><span>New here?</span></div><a class="btn auth-wide" href="#/register">Create an account</a>` : ""}<p class="muted small auth-links"><a href="#/status">Server status</a></p>`
    : kind === "new" ? `<p class="muted small auth-links">Have an account already? <a href="#/login">Sign in</a></p>` : "";
  $("#app").innerHTML = `<div class="center-page"><div class="card auth-card">
    <div class="brand">${brandHtml()}</div>
    <h2>${esc(title)}</h2><p class="muted">${esc(sub)}</p>${kind !== "first" && state.look.login_message ? `<div class="note small">${esc(state.look.login_message)}</div>` : ""}
    <form id="f">
      <label><span>Username${kind === "in" && r.on ? ` or ${mail}` : ""}</span><input name="username" autocomplete="username" autocapitalize="none" spellcheck="false" ${kind === "in" ? "" : 'maxlength="32"'} required autofocus></label>
      ${kind === "new" ? `<label><span>${r.gmail_only ? "Gmail address" : "Email address"}</span><input name="email" type="email" autocomplete="email" maxlength="254" placeholder="${r.gmail_only ? "you@gmail.com" : at.length ? "you@" + esc(at[0]) : "you@example.com"}" required><small class="muted">${at.length ? `It has to end with ${at.map((d) => "@" + esc(d)).join(" or ")}. ` : ""}Only you and this panel's admins see it. Don't use your ${r.gmail_only ? "Gmail" : "email"} password here.</small></label>` : ""}
      <label><span>Password${kind === "in" ? "" : " - 8 letters or more"}</span><input name="password" type="password" autocomplete="${kind === "in" ? "current-password" : "new-password"}" ${kind === "in" ? "" : 'minlength="8"'} required></label>
      ${kind !== "in" ? `<label><span>Password again</span><input name="password2" type="password" autocomplete="new-password" required></label>` : ""}
      ${kind === "new" && plans.length ? `<label><span>Plan</span><select name="plan"><option value="">I'll pick one later</option>${plans.map((p) => `<option value="${esc(p.id)}">${esc(p.name)}${p.price ? ", " + esc(p.price) : ""}: ${esc(planSize(p).slice(0, 2).join(", "))}</option>`).join("")}</select><small class="muted">An admin answers. You don't pay in this panel.</small></label>` : ""}
      <button class="btn-primary auth-wide">${esc(button)}</button>
    </form>${links}${kind === "first" ? "" : helpLine()}</div>${footerHtml()}</div>`;
  $("#f").onsubmit = async (e) => {
    e.preventDefault();
    const f = Object.fromEntries(new FormData(e.target)), b = $("#f .btn-primary");
    if (f.password2 !== undefined && f.password !== f.password2) return toast("The passwords don't match", true);
    b.disabled = true;
    const me = await run(() => submit(f));
    b.disabled = false;
    if (me && me.need_code) return codeStep(f, submit);
    if (me && me.waiting) return waitingStep(f.username);
    if (me) { state.me = me; location.hash = "#/dashboard"; }
  };
}
function waitingStep(name) {
  const card = $(".auth-card");
  card.querySelector("h2").textContent = "Your account is made";
  card.querySelector("p.muted").innerHTML = `Now an admin of this panel has to let you in. After that, sign in as <b>${esc(name)}</b> with your password.${contactHtml() ? ` Questions? ${contactHtml()}` : ""}`;
  $("#f").outerHTML = `<a class="btn btn-primary auth-wide" href="#/login">Back to sign in</a>`;
  $(".auth-links", card).remove(); $(".note", card)?.remove();
}
function codeStep(f, submit) {
  const card = $(".auth-card");
  card.querySelector("h2").textContent = "Two-factor sign-in";
  card.querySelector("p.muted").textContent = "Type the 6-digit code from your authenticator app. Lost your phone? Type one of your recovery codes.";
  $("#f").outerHTML = `<form id="f2"><label><span>Code</span><input name="code" autocomplete="one-time-code" inputmode="numeric" required autofocus></label>
    <button class="btn-primary" style="width:100%;justify-content:center">Sign in</button></form>`;
  $("#f2 input").focus();
  $("#f2").onsubmit = async (e) => {
    e.preventDefault();
    const me = await run(() => submit({ ...f, code: e.target.code.value }));
    if (me && !me.need_code) { state.me = me; location.hash = "#/dashboard"; }
  };
}
async function pageLogin() {
  try { const s = await api("GET", "/setup"); if (s.needs_setup) { location.hash = "#/setup"; return; } } catch {}
  await loadLook();
  authPage("in", "Sign in", state.look.company_name ? `Sign in to your servers at ${state.look.company_name}.` : "Sign in to run your game servers.", "Sign in", (f) => api("POST", "/login", { username: f.username, password: f.password, code: f.code }, { quiet401: true }));
}
// Somebody makes their own account, when the admin allows that.
async function pageRegister() {
  await loadLook();
  const r = state.look.register;
  if (!r || !r.on) { location.hash = "#/login"; return; }
  authPage("new", "Create an account", r.approve ? "An admin lets you in after you sign up." : "Then you can make your own game servers.", "Create account",
    (f) => api("POST", "/register", { username: f.username, email: f.email, password: f.password, plan: f.plan || "" }));
}
async function pageSetup() {
  authPage("first", "Welcome to " + state.look.panel_name, "Create the first admin account. You can add more users later.", "Create admin",
    (f) => api("POST", "/setup", { username: f.username, password: f.password }));
}

function powerButtons(s, small = false) {
  const c = small ? "btn-sm " : "";
  const busy = ["installing", "starting", "stopping"].includes(s.status);
  return `${s.status === "stopped" ? `<button class="${c}btn-green" data-power="start" data-id="${s.id}">${ico("play")} Start</button>` : ""}
    ${s.status === "running" || s.status === "starting" ? `<button class="${c}" data-power="restart" data-id="${s.id}">${ico("again")} Restart</button>
    <button class="${c}btn-stop" data-power="stop" data-id="${s.id}">${ico("stop")} Stop</button>` : ""}
    ${busy && s.status !== "installing" ? `<button class="${c}" data-power="kill" data-id="${s.id}" title="Force the process to end">Kill</button>` : ""}
    ${s.status === "installing" || s.status === "starting" ? `<button class="${c}btn-red" data-cancel="${s.id}" title="Stop it">&#10005; Cancel ${s.status === "starting" ? "start" : s.edition === "bot" ? "setup" : "download"}</button>` : ""}`;
}
function bindPower(root, after) {
  $$("[data-cancel]", root).forEach((b) => (b.onclick = async () => {
    b.disabled = true;
    await run(() => api("POST", `/servers/${b.dataset.cancel}/cancel`), "Cancelling");
    after && after();
  }));
  $$("[data-power]", root).forEach((b) => (b.onclick = async () => {
    const action = b.dataset.power;
    if (action === "kill" && !(await confirmBox("Kill it?", "This ends the process at once without saving. Use Stop when you can.", "Kill"))) return;
    b.disabled = true;
    await run(() => api("POST", `/servers/${b.dataset.id}/power`, { action }));
    after && after();
  }));
}

// "Python 3.12.3", without the long label from the create window.
const langName = (s) => `${{ node: "Node.js", jar: "Java", program: "Program" }[s.flavor] || s.flavor_label}${s.version && s.version !== "latest" ? " " + s.version : ""}`;

async function createBotModal(langs, examples) {
  const [r, owner] = await Promise.all([room(), ownerField()]);
  const m = modal(`<h2>Create a bot</h2>
    <form id="cb">
      <label><span>Name</span><input name="name" required maxlength="60" placeholder="My Discord bot"></label>
      <div class="form-grid">
        <label><span>Language</span><select name="lang">${langs.map((l) => `<option value="${l.id}">${esc(l.label)}</option>`).join("")}</select></label>
        <label id="cb-ver"><span>Version</span><select name="version"><option value="">Recommended</option></select></label>
      </div>
      <div class="note small" id="cb-note"></div>
      <label><span>Start with</span><select name="from"></select></label>
      <div id="cb-file" style="display:none"><input type="file" name="file" multiple><p class="muted small">A .zip of your bot's folder, or its files. Leave out node_modules, .venv and target: Rusty Panel Pro makes them.</p></div>
      ${powerFields(r, 512, r.limited ? 50 : 0, 64)}${owner}
      <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary" id="cb-go">Create</button></div>
    </form>`);
  const f = $("#cb", m);
  bindSlides(f, r);
  const showFrom = () => ($("#cb-file", m).style.display = f.from.value === "upload" ? "" : "none");
  let loadId = 0;
  const pick = async () => {
    const l = langs.find((x) => x.id === f.lang.value);
    $("#cb-note", m).textContent = l.note;
    f.from.innerHTML = (examples.includes(l.id) ? `<option value="example">A small Discord bot that works, to change</option>` : "") + `<option value="upload">My own files</option><option value="empty">An empty folder, I'll add files later</option>`;
    showFrom();
    const my = ++loadId;
    f.version.innerHTML = `<option value="">Recommended</option>`;
    $("#cb-ver", m).style.display = ["node", "go"].includes(l.id) ? "" : "none";
    if (!["node", "go"].includes(l.id)) return;
    const v = await run(() => api("GET", "/versions/" + l.id));
    if (v && my === loadId) f.version.innerHTML = v.versions.map((x, i) => `<option value="${esc(x)}">${esc(x)}${i ? "" : " (recommended)"}</option>`).join("");
  };
  f.lang.onchange = pick; f.from.onchange = showFrom; pick();
  f.onsubmit = async (e) => {
    e.preventDefault();
    const from = f.from.value;
    if (from === "upload" && !f.file.files.length) return toast("Pick your bot's files first", true);
    $("#cb-go", m).disabled = true;
    const s = await run(() => api("POST", "/servers", { name: f.name.value, edition: "bot", flavor: f.lang.value, version: f.version.value, example: from === "example", memory_mb: Number(f.memory_mb.value), cpu: Number(f.cpu.value), disk_mb: diskMb(f) || undefined, owner: f.owner ? f.owner.value : "" }));
    if (s && from === "upload") await run(() => uploadBot(s, f.file.files));
    $("#cb-go", m).disabled = false;
    if (s) { closeModal(); location.hash = `#/server/${s.id}`; }
  };
}
function uploadBot(s, files) {
  const fd = new FormData();
  for (const x of files) fd.append("file", x, x.name);
  return api("POST", `/servers/${s.id}/install-upload`, fd);
}

// Template: a Velocity proxy with two Paper servers behind it, and plugins.
async function networkModal() {
  const [{ plugins }, st] = await Promise.all([api("GET", "/networks"), isAdmin() ? api("GET", "/settings") : { default_memory_mb: 1024 }]);
  const where = { proxy: "proxy", lobby: "lobby", survival: "survival" };
  const m = modal(`<h2>Minecraft network</h2>
    <p class="muted small">Three servers in one go: a Velocity proxy that players join, and two Paper servers behind it. Rusty Panel Pro downloads them, connects them and adds the plugins you tick. Players start in the first Paper server and move with <span class="mono">/server name</span>.</p>
    <form id="nw">
      <div class="form-grid">
        <label><span>Proxy (Velocity)</span><input name="n0" required maxlength="60" value="Network"></label>
        <label><span>First server (Paper)</span><input name="n1" required maxlength="60" value="Lobby"></label>
        <label><span>Second server (Paper)</span><input name="n2" required maxlength="60" value="Survival"></label>
        <label><span>Paper version</span><select name="version"><option value="latest">Latest</option></select></label>
        <label><span>Memory for each Paper server (MB)</span><input name="memory_mb" type="number" min="512" step="256" value="${st.default_memory_mb}"></label>
      </div>
      <span class="muted small">Plugins, free from Modrinth. You can add or remove any later in each server's Add-on store.</span>
      <div style="margin:6px 0 14px">${plugins.map((p) => `<label class="check"><input type="checkbox" name="pl" value="${p.id}" ${p.picked ? "checked" : ""}> <span ><b>${esc(p.name)}</b> ${esc(p.what)} <span class="muted small">(${p.on.map((x) => where[x]).join(", ")})</span></span></label>`).join("")}</div>
      <label class="check"><input type="checkbox" name="start" checked> <span >Start all three when they're ready</span></label>
      <label class="check"><input type="checkbox" name="accept_eula" required> <span >I accept the <a href="https://aka.ms/MinecraftEULA" target="_blank" rel="noopener">Minecraft End User License Agreement (EULA)</a></span></label>
      <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary" id="nw-go">Create the network</button></div>
    </form>`, { wide: true });
  const f = $("#nw", m);
  const boxes = $$("input[name=pl]", f);
  const box = (id) => boxes.find((b) => b.value === id);
  // A plugin and the one it can't work without go on and off together.
  boxes.forEach((b) => (b.onchange = () => {
    const p = plugins.find((x) => x.id === b.value);
    if (b.checked && p.needs) box(p.needs).checked = true;
    if (!b.checked) plugins.filter((x) => x.needs === p.id).forEach((x) => (box(x.id).checked = false));
  }));
  api("GET", "/versions/paper").then((v) => { f.version.innerHTML = `<option value="latest">Latest</option>` + v.versions.slice(0, 60).map((x) => `<option>${esc(x)}</option>`).join(""); }).catch((e) => toast(e.message, true));
  f.onsubmit = async (e) => {
    e.preventDefault();
    $("#nw-go", m).disabled = true;
    const r = await run(() => api("POST", "/networks", { names: [f.n0.value, f.n1.value, f.n2.value], version: f.version.value, memory_mb: Number(f.memory_mb.value) || 2048,
      plugins: boxes.filter((b) => b.checked).map((b) => b.value), start: f.start.checked, accept_eula: f.accept_eula.checked }), "Downloading three servers. Watch each one's Terminal.");
    $("#nw-go", m).disabled = false;
    if (r) { closeModal(); location.hash = `#/server/${r.servers[0].id}`; }
  };
}

// ---------- server page ----------
function joinBox(s) {
  const here = location.hostname, host = ["localhost", "127.0.0.1", "[::1]"].includes(here) ? "this computer's address" : here;
  if (s.edition === "bot") return `<h2>Its web page</h2><p class="small" style="margin:0"><a href="http://${esc(here)}:${s.port}" target="_blank" rel="noopener" class="mono">http://${esc(here)}:${s.port}</a> <span class="muted">(the bot gets the port in the PORT variable)</span></p>`;
  const addr = (port, usual) => `<button type="button" class="addr mono" data-copy="${esc(host)}${port === usual ? "" : ":" + port}" title="Copy">${esc(host)}${port === usual ? "" : ":" + port}</button>`;
  const split = (port) => `<button type="button" class="addr mono" data-copy="${esc(host)}" title="Copy">${esc(host)}</button> port <button type="button" class="addr mono" data-copy="${port}" title="Copy">${port}</button>`;
  const rows = [];
  if (s.edition === "java" && s.flavor !== "waterdogpe") rows.push(["Java players", "Multiplayer, then Add Server", addr(s.port, 25565), `${s.port} (TCP)`]);
  if (s.edition === "bedrock" || s.flavor === "waterdogpe") rows.push(["Bedrock players", "Play, then Servers, then Add Server", split(s.port), `${s.port} (UDP)`]);
  if (s.bedrock_port) rows.push(["Bedrock players", "Play, then Servers, then Add Server", split(s.bedrock_port), `${s.bedrock_port} (UDP)`]);
  if (s.edition === "game") rows.push(["Players", s.flavor === "rust-game" ? `press F1 in the game and type <span class="mono">client.connect ${esc(host)}:${s.port}</span>` : s.flavor === "palworld" ? "Join Multiplayer Game, then type this at the bottom" : "Connect to this address in the game", addr(s.port, 0), s.game ? s.game.ports.map((p, i) => `${i ? s.ports[p.id] || p.port : s.port} (${p.protocol.toUpperCase()})`).join(", ") : s.port]);
  return `<h2>How to join</h2>${rows.map(([who, where, a, ports]) => `<div class="join-row"><div><b>${who}</b><div class="muted small">${where}</div></div><div>${a}</div><div class="muted small">For friends far away, forward port ${ports} on your router to this computer. They use your public address.</div></div>`).join("")}
    ${s.behind_proxy && s.behind_proxy.length ? `<p class="small" style="margin:8px 0 0"><b>This server is behind ${esc(s.behind_proxy.join(", "))}.</b> ${s.edition === "java" ? "Players join through the proxy, and this server turns away anyone who comes another way." : "Players should join through the proxy. It checks Xbox sign-ins, so this server trusts it: don't forward this server's own port on your router."}</p>` : ""}`;
}
const TAB_PERM = { schedule: "schedule", backups: "backups", files: "files", config: "config", players: "players", addons: "addons", update: "update", variables: "config", setup: "update" };
const can = (perm) => isAdmin() || (state.me && (state.me.permissions || []).includes(perm));
const canTab = (k) => (k === "discord" ? isAdmin() : !TAB_PERM[k] || can(TAB_PERM[k]));
const TABS = [["terminal", "Terminal"], ["schedule", "Schedule"], ["backups", "Backups"], ["files", "Files"], ["config", "Config"], ["metrics", "Metrics"], ["players", "Players"], ["addons", "Add-on store"], ["discord", "Discord"], ["update", "Update Center"]];
const GAME_TABS = [["terminal", "Terminal"], ["config", "Settings"], ["files", "Files"], ["backups", "Backups"], ["schedule", "Schedule"], ["metrics", "Metrics"], ["update", "Update"]];
const BOT_TABS = [["terminal", "Terminal"], ["variables", "Variables"], ["files", "Files"], ["setup", "Setup"], ["schedule", "Schedule"], ["backups", "Backups"], ["config", "Config"], ["metrics", "Metrics"]];

async function pageServer(id, tab = "terminal") {
  const s = await api("GET", "/servers/" + id);
  const bot = s.edition === "bot", game = s.edition === "game";
  const tabList = bot ? BOT_TABS : game ? GAME_TABS : TABS;
  if (!tabList.some(([k]) => k === tab)) tab = "terminal";
  await shell(id, `
    <div class="server-head"><div class="s-main">${kindIcon(s)}<div class="s-text"><h1 class="ellip">${esc(s.name)}</h1><div class="s-sub">${esc(kindText(s))}${isAdmin() && s.owner_name ? " &middot; " + esc(s.owner_name) : ""} <span id="sv-status">${badge(s.status)}</span></div></div></div>
      <div class="row" id="sv-power"></div></div>
    <div id="sv-renew"></div>
    <div class="meters" id="sv-stats"></div>
    <div class="tabs">${tabList.filter(([k]) => canTab(k)).map(([k, label]) => `<a href="#/server/${id}/${k}" class="${tab === k ? "active" : ""}">${label}</a>`).join("")}</div>
    <div id="tab"></div>
    ${tab === "terminal" && s.port ? `<div class="card join" id="sv-join">${joinBox(s)}</div>` : ""}`);
  $$("[data-copy]").forEach((b) => (b.onclick = () => navigator.clipboard ? navigator.clipboard.writeText(b.dataset.copy).then(() => toast("Copied")) : toast(b.dataset.copy)));
  $("#crumb").innerHTML = `<a href="#/">Servers</a> / ${esc(s.name)}`;
  let shownPower = "", shownRenew = "";
  const refresh = async () => {
    const cur = await api("GET", "/servers/" + id);
    $("#sv-status").innerHTML = badge(cur.status);
    syncNavDot(cur);
    const power = (can("power") && (cur.proxy_servers || []).length ? `<button data-all="start" title="Start the servers behind this proxy, then the proxy">Start all</button><button data-all="stop" title="Stop the proxy, then the servers behind it">Stop all</button>` : "") + (can("schedule") ? `<button id="sv-timer" title="Restart every 24 hours, stop in 5 minutes and more">${ico("clock")} Timers</button>` : "") + (mine(cur) && state.sys && state.sys.may_create ? `<button id="sv-clone" title="Make a copy of this server on a new port">Copy</button>` : "") + (can("power") ? powerButtons(cur) : "");
    if (power !== shownPower) {
      $("#sv-power").innerHTML = shownPower = power;
      $$("[data-all]").forEach((b) => (b.onclick = () => powerAll(cur, b.dataset.all, refresh)));
      if ($("#sv-clone")) $("#sv-clone").onclick = () => cloneModal(cur);
      bindPower($("#sv-power"), refresh);
      if ($("#sv-timer")) $("#sv-timer").onclick = () => timerMenu(cur, () => { if (location.hash.endsWith("/schedule")) pageServer(id, "schedule"); else toast("See all timers in the Schedule tab"); });
    }
    const renew = renewHtml(cur) + idleHtml(cur, true);
    if (renew !== shownRenew) { $("#sv-renew").innerHTML = shownRenew = renew; bindRenew($("#sv-renew"), refresh); }
    const on = cur.status === "running" || cur.status === "starting", top = cur.cpu_limit || ((state.sys && state.sys.docker && state.sys.docker.cpus) || 4) * 100;
    $("#sv-stats").innerHTML = (bot ? "" : meter("Players", cur.players.length, cur.max_players, `${cur.players.length}${cur.max_players ? " of " + cur.max_players : ""}`))
      + meter("Processor", on ? cur.cpu : 0, top, `${on ? cur.cpu.toFixed(0) : 0}%${cur.cpu_limit ? ` of ${cur.cpu_limit}%` : ""}`)
      + meter("Memory", on ? cur.memory_used : 0, cur.memory_mb * 1048576, `${on ? fmtBytes(cur.memory_used) : "0"} of ${gb(cur.memory_mb)}`)
      + (cur.disk ? meter("Disk", cur.disk.used, cur.disk.limit, `${fmtBytes(cur.disk.used)} of ${gb(cur.disk_limit)}`) : "")
      + `<div class="meter"><div class="meter-top"><span>Online for</span><b>${on ? esc(fmtUptime(cur.started_at)) : "-"}</b></div><div class="muted small">${on && cur.started_at ? "Since " + esc(fmtDate(cur.started_at)) : "Press Start to bring it online"}</div></div>`;
    return cur;
  };
  await refresh();
  every(3000, () => refresh().catch(() => {}));
  // The dots of the others too: a network's servers start and stop together.
  every(4000, () => api("GET", "/servers").then((l) => l.forEach(syncNavDot)).catch(() => {}));
  const tabs = { terminal: tabTerminal, players: tabPlayers, files: tabFiles, backups: tabBackups, addons: tabAddons, config: tabConfig, update: tabUpdate, schedule: tabSchedule, metrics: tabMetrics, discord: tabDiscord, variables: tabVariables, setup: tabSetup };
  if (bot) tabs.config = tabBotConfig;
  if (game) { tabs.config = tabGameConfig; tabs.update = tabGameUpdate; }
  await (canTab(tab) ? tabs[tab] || tabTerminal : tabTerminal)(s);
}

// Start or stop a proxy together with the servers behind it.
async function powerAll(s, action, after) {
  const all = await api("GET", "/servers");
  const behind = s.proxy_servers.map((id) => all.find((x) => x.id === id)).filter(Boolean);
  const list = action === "start" ? [...behind, s] : [s, ...behind];
  const wanted = list.filter((x) => (action === "start" ? x.status === "stopped" : ["running", "starting"].includes(x.status)));
  if (!wanted.length) return toast(action === "start" ? "They're all on already" : "They're all off already");
  toast(`${action === "start" ? "Starting" : "Stopping"} ${wanted.map((x) => x.name).join(", ")}`);
  await Promise.all(wanted.map((x) => run(() => api("POST", `/servers/${x.id}/power`, { action }))));
  after && after();
}

function lineClass(l) {
  if (l.startsWith("[Panel]")) return "panel";
  if (l.startsWith("> ")) return "cmd";
  if (/ERROR|SEVERE|Exception/.test(l)) return "err";
  if (/WARN/.test(l)) return "warn";
  if (/joined the game|Player connected/.test(l)) return "join";
  return "";
}
const cleanLine = (l) => l.replace(/\x1b\[[0-9;]*[A-Za-z]/g, "").replace(/§./g, "");

function tabTerminal(s) {
  $("#tab").innerHTML = `<div class="console" id="console"></div>
    <form class="console-input" id="cmd-form"><input id="cmd" placeholder="${s.edition === "bot" ? "Type something for the bot to read, if it reads its console" : s.edition === "game" ? (s.game && !s.game.console ? "This game takes no commands" : s.game && s.game.commands.length ? "Type help to see the commands" : "Type a command") : "Type a command, like say Hello or list"}" autocomplete="off"><button class="btn-primary">Send</button></form>`;
  const box = $("#console");
  const add = (line) => {
    const atBottom = box.scrollTop + box.clientHeight >= box.scrollHeight - 30;
    const div = document.createElement("div");
    const l = cleanLine(line); div.className = lineClass(l); div.textContent = l;
    box.appendChild(div);
    while (box.childElementCount > 1500) box.firstChild.remove();
    if (atBottom) box.scrollTop = box.scrollHeight;
  };
  const connect = () => {
    const ws = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/servers/${s.id}/console`);
    state.ws = ws;
    ws.onmessage = (ev) => {
      const m = JSON.parse(ev.data);
      if (m.t === "history") { box.innerHTML = ""; m.d.forEach(add); box.scrollTop = box.scrollHeight; }
      else if (m.t === "line") add(m.d);
      else if (m.t === "status") $("#sv-status").innerHTML = badge(m.d);
    };
    ws.onclose = () => { if (state.ws === ws) setTimeout(() => { if (state.ws === ws) connect(); }, 2000); };
  };
  connect();
  const hist = []; let hi = 0;
  const input = $("#cmd");
  $("#cmd-form").onsubmit = (e) => {
    e.preventDefault();
    const c = input.value.trim(); if (!c) return;
    if (state.ws && state.ws.readyState === 1) state.ws.send(c); else run(() => api("POST", `/servers/${s.id}/command`, { command: c }));
    hist.push(c); hi = hist.length; input.value = "";
  };
  input.onkeydown = (e) => {
    if (e.key === "ArrowUp" && hi > 0) { hi--; input.value = hist[hi]; e.preventDefault(); }
    if (e.key === "ArrowDown") { hi = Math.min(hist.length, hi + 1); input.value = hist[hi] || ""; e.preventDefault(); }
  };
  input.focus();
}

async function tabPlayers(s) {
  if (["waterdogpe", "velocity"].includes(s.flavor)) return tabProxyPlayers(s);
  const java = s.edition === "java";
  const doAction = async (action, name) => {
    const r = await run(() => api("POST", `/servers/${s.id}/players`, { action, name }));
    if (r) toast(r.message || "Done");
    setTimeout(draw, 800);
  };
  const draw = async () => {
    const [cur, known] = await Promise.all([api("GET", "/servers/" + s.id), api("GET", `/servers/${s.id}/players`)]);
    const opIds = known.op_ids || known.ops;
    const opsCard = `<div class="card"><h3>Operators <span class="muted">(${known.ops.length})</span></h3>
      <form class="row" id="op-form" style="margin-bottom:10px"><input name="name" placeholder="Player name, spaces are fine" maxlength="32" required style="flex:1;min-width:140px"><button class="btn-primary btn-sm">Make op</button></form>
      ${known.ops.length ? `<table><tbody>${known.ops.map((n, i) => `<tr><td>${esc(n)}</td><td class="actions"><button class="btn-sm" data-pa="deop" data-n="${esc(opIds[i])}">Remove op</button></td></tr>`).join("")}</tbody></table>` : `<div class="muted">None</div>`}
      <p class="muted small" style="margin:8px 0 0">${java || isPhp(s)
        ? "The server must be running to change operators."
        : "You can add players who are offline too. Rusty Panel Pro keeps the list and makes them op again each time they join, so op stays even behind a WaterdogPE proxy, where Bedrock can't save it."}</p></div>`;
    const acts = (name) => `<button class="btn-sm" data-pa="kick" data-n="${esc(name)}">Kick</button>
      <button class="btn-sm" data-pa="op" data-n="${esc(name)}">Make op</button>
      ${java || isPhp(s) ? `<button class="btn-sm btn-red" data-pa="ban" data-n="${esc(name)}">Ban</button>` : ""}`;
    const list = (title, names, action, label) => `<div class="card"><h3>${title} <span class="muted">(${names.length})</span></h3>
      ${names.length ? `<table><tbody>${names.map((n) => `<tr><td>${esc(n)}</td><td class="actions">${action ? `<button class="btn-sm" data-pa="${action}" data-n="${esc(n)}">${label}</button>` : ""}</td></tr>`).join("")}</tbody></table>` : `<div class="muted">None</div>`}</div>`;
    $("#tab").innerHTML = `
      ${cur.status !== "running" ? `<div class="note warn">The server is ${esc(cur.status)}. Start it to see who's online and to use player actions.</div>` : ""}
      <div class="card"><div class="card-head"><h2>Online now (${cur.players.length})</h2>
        <form class="row" id="pa-form"><input name="name" placeholder="Player name" style="width:180px" required>
          <select name="action" style="width:auto"><option value="whitelist">${java || isPhp(s) ? "Add to whitelist" : "Add to allowlist"}</option><option value="op">Make op</option><option value="deop">Remove op</option><option value="kick">Kick</option>${java || isPhp(s) ? `<option value="ban">Ban</option><option value="pardon">Unban</option>` : ""}</select>
          <button class="btn-primary">Do it</button></form></div>
        ${cur.players.length ? `<table><tbody>${cur.players.map((n) => `<tr><td><b>${esc(n)}</b></td><td class="actions">${acts(n)}</td></tr>`).join("")}</tbody></table>` : `<div class="empty">Nobody is online.</div>`}
      </div>
      <div class="grid">
        ${opsCard}
        ${list(java || isPhp(s) ? "Whitelist" : "Allowlist", known.whitelist, "unwhitelist", "Remove")}
        ${java || isPhp(s) ? list("Banned", known.banned, "pardon", "Unban") : ""}
        ${isPhp(s) ? "" : list("Seen before", known.seen, "op", "Make op")}
      </div>`;
    $$("[data-pa]").forEach((b) => (b.onclick = () => doAction(b.dataset.pa, b.dataset.n)));
    const of = $("#op-form");
    if (of) of.onsubmit = (e) => { e.preventDefault(); doAction("op", of.name.value.trim()); };
    $("#pa-form").onsubmit = async (e) => {
      e.preventDefault();
      const f = e.target;
      doAction(f.action.value, f.name.value.trim());
    };
  };
  await draw();
  every(5000, () => { if (!document.activeElement || !document.activeElement.closest("#pa-form, #op-form")) draw().catch(() => {}); });
}

// A proxy has no op, kick or allowlist of its own: those are done on the servers behind it.
async function tabProxyPlayers(s) {
  const draw = async () => {
    const [cur, all] = await Promise.all([api("GET", "/servers/" + s.id), api("GET", "/servers")]);
    const behind = all.filter((x) => (cur.proxy_servers || []).includes(x.id));
    $("#tab").innerHTML = `
      ${cur.status !== "running" ? `<div class="note warn">The proxy is ${esc(cur.status)}. Start it to see who's online.</div>` : ""}
      <div class="card"><h2>Online through the proxy (${cur.players.length})</h2>
        ${cur.players.length ? `<table><tbody>${cur.players.map((n) => `<tr><td><b>${esc(n)}</b></td></tr>`).join("")}</tbody></table>` : `<div class="empty">Nobody is online.</div>`}
        <p class="muted small" style="margin:10px 0 0">A proxy has no operators, kick or allowlist of its own. Do those on the Players tab of the server the player is on${behind.length ? ":" : "."}</p>
        ${behind.length ? `<div class="row" style="flex-wrap:wrap;gap:8px;margin-top:8px">${behind.map((x) => `<a class="btn btn-sm" href="#/server/${esc(x.id)}/players">${esc(x.name)} players</a>`).join("")}</div>` : ""}
        ${s.flavor === "waterdogpe" ? `<p class="muted small" style="margin:10px 0 0">Players move between servers with <span class="mono">/server name</span> in the game. Who can use it is set in Config.</p>` : `<p class="muted small" style="margin:10px 0 0">Players move between servers with <span class="mono">/server name</span> in the game.</p>`}
      </div>`;
  };
  await draw();
  every(5000, () => draw().catch(() => {}));
}

async function tabFiles(s, path = "") {
  const parts = path.split("/").filter(Boolean);
  const entries = await api("GET", `/servers/${s.id}/files?path=${enc(path)}`);
  const join = (n) => (path ? path + "/" : "") + n;
  $("#tab").innerHTML = `<div class="card">
    <div class="card-head">
      <div class="crumbs"><a href="#" data-dir="">&#128193; root</a>${parts.map((p, i) => ` / <a href="#" data-dir="${esc(parts.slice(0, i + 1).join("/"))}">${esc(p)}</a>`).join("")}</div>
      <div class="row"><button class="btn-sm" id="f-newfile">New file</button><button class="btn-sm" id="f-newdir">New folder</button>
        <label class="btn btn-sm btn-primary" style="margin:0">Upload<input type="file" id="f-up" multiple hidden></label></div>
    </div>
    <div class="dropzone small" id="drop">Drop files here to upload them to this folder</div>
    <div class="table-wrap"><table><thead><tr><th>Name</th><th>Size</th><th>Changed</th><th></th></tr></thead><tbody>
      ${parts.length ? `<tr><td colspan="4"><a href="#" data-dir="${esc(parts.slice(0, -1).join("/"))}">&#8617; ..</a></td></tr>` : ""}
      ${entries.map((e) => `<tr>
        <td><span class="file-name" data-${e.is_dir ? "dir" : "file"}="${esc(join(e.name))}"><span class="file-icon">${e.is_dir ? "&#128193;" : "&#128196;"}</span>${esc(e.name)}</span></td>
        <td>${e.is_dir ? "" : fmtBytes(e.size)}</td><td class="muted">${fmtDate(e.modified)}</td>
        <td class="actions">${e.is_dir ? "" : `<a class="btn btn-sm" href="/api/servers/${s.id}/files/download?path=${enc(join(e.name))}">Download</a>`}
          <button class="btn-sm" data-rename="${esc(join(e.name))}">Rename</button>
          <button class="btn-sm btn-red" data-del="${esc(join(e.name))}">Delete</button></td></tr>`).join("")}
      ${entries.length ? "" : `<tr><td colspan="4" class="empty">This folder is empty</td></tr>`}
    </tbody></table></div></div>`;
  const reload = () => tabFiles(s, path);
  $$("[data-dir]").forEach((a) => (a.onclick = (e) => { e.preventDefault(); tabFiles(s, a.dataset.dir); }));
  $$("[data-file]").forEach((a) => (a.onclick = () => editFile(s, a.dataset.file, reload)));
  $$("[data-del]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Delete " + b.dataset.del + "?", "This can't be undone. Make a backup first if you're not sure.", "Delete"))) return;
    await run(() => api("POST", `/servers/${s.id}/files/delete`, { path: b.dataset.del }), "Deleted"); reload();
  }));
  $$("[data-rename]").forEach((b) => (b.onclick = async () => {
    const from = b.dataset.rename; const base = from.split("/").pop();
    const to = await promptBox("Rename", "New name", base); if (!to || to === base) return;
    await run(() => api("POST", `/servers/${s.id}/files/rename`, { from, to: join(to) }), "Renamed"); reload();
  }));
  $("#f-newdir").onclick = async () => { const n = await promptBox("New folder", "Folder name"); if (n) { await run(() => api("POST", `/servers/${s.id}/files/mkdir`, { path: join(n) })); reload(); } };
  $("#f-newfile").onclick = async () => { const n = await promptBox("New file", "File name"); if (n) { await run(() => api("PUT", `/servers/${s.id}/files/content`, { path: join(n), content: "" })); reload(); } };
  const upload = async (files) => {
    if (!files.length || !(await fitsDisk(s, files))) return;
    const fd = new FormData(); for (const f of files) fd.append("file", f, f.name);
    toast(`Uploading ${files.length} file(s)...`);
    await run(() => api("POST", `/servers/${s.id}/files/upload?path=${enc(path)}`, fd), "Uploaded"); reload();
  };
  $("#f-up").onchange = (e) => upload(e.target.files);
  const drop = $("#drop");
  drop.ondragover = (e) => { e.preventDefault(); drop.classList.add("over"); };
  drop.ondragleave = () => drop.classList.remove("over");
  drop.ondrop = (e) => { e.preventDefault(); drop.classList.remove("over"); upload(e.dataTransfer.files); };
}

async function editFile(s, path, after) {
  const r = await run(() => api("GET", `/servers/${s.id}/files/content?path=${enc(path)}`));
  if (!r) return;
  const m = modal(`<div class="card-head"><h2 class="mono">${esc(path)}</h2><span class="muted small">Ctrl+S saves</span></div>
    <textarea class="editor" id="ed" spellcheck="false"></textarea>
    <div class="modal-foot"><button data-close>Close</button><button class="btn-primary" id="save">Save</button></div>`, { wide: true });
  const ed = $("#ed", m); ed.value = r.content;
  const save = async () => { await run(() => api("PUT", `/servers/${s.id}/files/content`, { path, content: ed.value }), "Saved"); after && after(); };
  $("#save", m).onclick = save;
  ed.onkeydown = (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key === "s") { e.preventDefault(); save(); }
    if (e.key === "Tab") { e.preventDefault(); const p = ed.selectionStart; ed.setRangeText("    ", p, ed.selectionEnd, "end"); }
  };
}

async function tabBackups(s) {
  const list = await api("GET", `/servers/${s.id}/backups`);
  $("#tab").innerHTML = `<div class="card">
    <div class="card-head"><h2>Backups</h2><button class="btn-primary" id="b-new">Back up now</button></div>
    <p class="muted small">A backup is a zip of the whole server folder. Restoring replaces the server folder with the backup, so stop the server first.</p>
    ${list.length ? `<table><thead><tr><th>Backup</th><th>Size</th><th>Made</th><th></th></tr></thead><tbody>
      ${list.map((b) => `<tr><td class="mono">${esc(b.name)}</td><td>${fmtBytes(b.size)}</td><td class="muted">${fmtDate(b.created)}</td>
        <td class="actions"><a class="btn btn-sm" href="/api/servers/${s.id}/backups/${enc(b.name)}">Download</a>
        <button class="btn-sm btn-yellow" data-restore="${esc(b.name)}">Restore</button>
        <button class="btn-sm btn-red" data-del="${esc(b.name)}">Delete</button></td></tr>`).join("")}
    </tbody></table>` : `<div class="empty">No backups yet.</div>`}</div>
    <div class="card"><h2>Backup settings</h2><form id="bset">
      <label><span>Leave out of backups (one per line: a folder like <span class="mono">logs</span>, a file, or <span class="mono">*.log</span>)</span>
        <textarea name="exclude" rows="4" class="mono" placeholder="logs&#10;cache&#10;plugins/dynmap/web">${esc((s.backup_exclude || []).join("\n"))}</textarea></label>
      <label class="check"><input type="checkbox" name="compress" ${s.backup_compress !== false ? "checked" : ""}> <span >Compress backups (smaller, but slower to make)</span></label>
      <label class="check"><input type="checkbox" name="before" ${s.backup_before_update !== false ? "checked" : ""}> <span >Back up before every update in Update Center</span></label>
      <button class="btn-primary">Save backup settings</button></form></div>`;
  $("#bset").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    const r = await run(() => api("PUT", "/servers/" + s.id, { backup_exclude: f.exclude.value.split("\n").map((x) => x.trim()).filter(Boolean), backup_compress: f.compress.checked, backup_before_update: f.before.checked }), "Backup settings saved");
    if (r) Object.assign(s, r);
  };
  $("#b-new").onclick = async (e) => {
    e.target.disabled = true; e.target.textContent = "Backing up...";
    await run(() => api("POST", `/servers/${s.id}/backups`), "Backup made"); tabBackups(s);
  };
  $$("[data-restore]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Restore " + b.dataset.restore + "?", "Everything in the server folder is replaced by this backup. Changes since then are lost.", "Restore"))) return;
    await run(() => api("POST", `/servers/${s.id}/backups/${enc(b.dataset.restore)}/restore`), "Restored");
  }));
  $$("[data-del]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Delete " + b.dataset.del + "?", "This backup will be gone for good.", "Delete"))) return;
    await run(() => api("DELETE", `/servers/${s.id}/backups/${enc(b.dataset.del)}`), "Deleted"); tabBackups(s);
  }));
}

async function tabAddons(s) {
  const java = s.edition === "java";
  const { sources } = await api("GET", `/servers/${s.id}/addons/sources`);
  if (!sources.length) {
    $("#tab").innerHTML = `<div class="card"><h2>Add-on store</h2><div class="note">${s.flavor === "pumpkin"
      ? "Pumpkin can't run Java plugins or mods from the store yet. Its own plugins go in the plugins folder in Files."
      : "This server type has no add-ons in the store."}</div></div>`;
    return;
  }
  const startOn = sessionStorage.getItem("addonView") === "installed" ? "installed" : "browse";
  $("#tab").innerHTML = `
    <div class="subtabs"><button data-view="browse" class="${startOn === "browse" ? "on" : ""}">Browse</button><button data-view="installed" class="${startOn === "installed" ? "on" : ""}">Installed <span class="count" id="inst-count"></span></button></div>
    <div class="card" id="view-installed" style="${startOn === "installed" ? "" : "display:none"}"><div class="card-head"><h2>Installed on this server</h2>
      <label class="btn btn-sm" style="margin:0">Upload ${isPhp(s) ? ".phar plugin" : java ? (s.addons === "mods" ? "mod .jar / .zip" : ".jar / .zip") : ".mcaddon / .mcpack / .mcworld"}<input type="file" id="a-up" multiple hidden accept="${isPhp(s) ? ".phar" : java ? ".jar,.zip" : ".mcaddon,.mcpack,.mcworld,.zip"}"></label></div>
      <div id="installed"><div class="spinner"></div></div></div>
    <div class="card" id="view-browse" style="${startOn === "browse" ? "" : "display:none"}"><div class="card-head"><h2>Add-on store</h2>
      <form class="row" id="search" style="flex:1;max-width:720px">
        <select name="source" style="width:auto">${sources.map((x) => `<option value="${x.id}">${esc(x.label)}</option>`).join("")}</select>
        <select name="kind" style="width:auto"></select>
        <input name="q" placeholder="Search add-ons" class="grow" style="width:auto">
        <button class="btn-primary">Search</button></form></div>
      <div id="source-note"></div>
      <div class="grid" id="results"></div>
      <div class="row" style="justify-content:center;margin-top:14px" id="more"></div></div>`;
  const f = $("#search");
  const showView = (v) => {
    sessionStorage.setItem("addonView", v);
    $$(".subtabs button").forEach((b) => b.classList.toggle("on", b.dataset.view === v));
    $("#view-installed").style.display = v === "installed" ? "" : "none";
    $("#view-browse").style.display = v === "browse" ? "" : "none";
  };
  $$(".subtabs button").forEach((b) => (b.onclick = () => showView(b.dataset.view)));
  const notes = {
    poggit: `<div class="note small">From <a href="https://poggit.pmmp.io/plugins" target="_blank" rel="noopener">Poggit</a>. Only plugins made for PocketMine API ${s.flavor === "pocketmine" ? "5, which this server runs," : "3, which BetterAltay runs,"} are shown. <b>Install</b> puts the .phar in the plugins folder; restart the server to load it.</div>`,
    cloudburst: `<div class="note small">From <a href="https://cloudburstmc.org/resources/categories/waterdogpe-plugins.32/" target="_blank" rel="noopener">CloudburstMC</a>, the WaterdogPE plugin list. <b>Open</b> takes you to its page: download the .jar there, then use <b>Upload</b> in Installed and restart the proxy.</div>`,
    vatonage: `<div class="note small">From <a href="https://vatonage.com" target="_blank" rel="noopener">Vatonage</a>. <b>Open</b> takes you to its page: download the add-on there, then use <b>Upload</b> in Installed. Some are paid Marketplace packs.</div>`,
    modrinth: s.flavor === "vanilla"
      ? `<div class="note">Vanilla servers can't run plugins. Data packs work, or switch to a Paper server for plugins.</div>`
      : `<div class="note small">From <a href="https://modrinth.com" target="_blank" rel="noopener">Modrinth</a>, matched to your server's version.</div>`,
    catalog: `<div class="note small">Add-ons from GitHub releases. Admins can add more in Panel settings. Add-ons that need experiments, like Beta APIs, only work in a world that had them turned on when it was made: make the world in Minecraft with them on and upload it in Files.</div>`,
    curseforge: `<div class="note small">From <a href="https://www.curseforge.com/minecraft${java ? "" : "-bedrock"}" target="_blank" rel="noopener">CurseForge</a>${java ? ", matched to your server's version" : ""}. Some authors only allow downloads on the CurseForge site; for those, download the file there and use Upload.${sources.find((x) => x.id === "curseforge")?.proxy ? ` Rusty Panel Pro is using a free public proxy because no CurseForge key is set, so it can be slow, and CurseForge may refuse downloads. ${isAdmin() ? `A free key in <a href="#/settings">Panel settings</a> fixes both.` : ""}` : ""}</div>`,
  };
  const pickSource = () => {
    const src = sources.find((x) => x.id === f.source.value);
    f.kind.innerHTML = src.kinds.map((k) => `<option value="${k.id}">${esc(k.label)}</option>`).join("");
    f.kind.style.display = src.kinds.length > 1 ? "" : "none";
    f.q.placeholder = src.id === "modrinth" ? (s.addons === "mods" ? "Search mods, like Sodium or JEI" : "Search plugins, like WorldEdit or EssentialsX") : src.id === "catalog" ? "Search the catalog" : src.id === "vatonage" ? "Search Vatonage, like backpacks or create" : src.id === "cloudburst" ? "Search WaterdogPE plugins, like maintenance" : src.id === "poggit" ? "Search Poggit plugins, like EconomyAPI" : "Search CurseForge";
    $("#source-note").innerHTML = src.ready ? notes[src.id] || ""
      : `<div class="note warn">CurseForge is off. ${isAdmin() ? `Add a key or a proxy in <a href="#/settings">Panel settings</a>.` : "Ask an admin to turn it on in Panel settings."}</div>`;
    $("#results").innerHTML = ""; $("#more").innerHTML = "";
    if (src.ready) search();
  };
  const drawInstalled = async () => {
    const r = await api("GET", `/servers/${s.id}/addons/installed`);
    $("#inst-count").textContent = r.items.length || "";
    $("#installed").innerHTML = r.items.length ? `<div class="bulk-bar">
        <label class="check"><input type="checkbox" id="sel-all"> <span>Select all</span></label>
        <span class="muted small" id="sel-count"></span>
        <button class="btn-sm btn-red" id="rm-sel" disabled>Remove selected</button></div>
      <div class="addon-list">${r.items.map((i) => `<label class="addon-row">
        <input type="checkbox" class="sel" value="${esc(i.id)}" data-name="${esc(i.name)}">
        ${i.icon ? `<img class="addon-icon" src="/api/servers/${s.id}/addons/icon/${enc(i.icon)}" alt="" data-letter="${esc((i.name || "?")[0].toUpperCase())}">` : phIcon(i.name, "addon-icon ph")}
        <div class="addon-main"><div class="addon-name">${esc(i.name)}</div>
          ${i.description ? `<div class="addon-desc">${esc(i.description)}</div>` : i.file ? `<div class="addon-desc mono">${esc(i.file)}</div>` : ""}
          <div class="addon-tags">${(i.parts || []).map((p) => `<span class="tag">${esc(p)}</span>`).join("")}${i.version ? `<span class="tag muted-tag">v${esc(i.version)}</span>` : ""}${i.size ? `<span class="tag muted-tag">${fmtBytes(i.size)}</span>` : ""}</div></div>
        <button type="button" class="btn-sm btn-quiet" data-uninstall="${esc(i.id)}" data-name="${esc(i.name)}" title="Take it off this server">Remove</button></label>`).join("")}</div>`
      : `<div class="empty">Nothing installed yet. Find add-ons in Browse, or upload a file.</div>`;
    $$("#installed img.addon-icon").forEach((img) => (img.onerror = () => { const d = document.createElement("div"); d.className = "addon-icon ph"; d.textContent = img.dataset.letter; img.replaceWith(d); }));
    const boxes = $$("#installed .sel");
    const sync = () => {
      const on = boxes.filter((b) => b.checked);
      if ($("#rm-sel")) { $("#rm-sel").disabled = !on.length; $("#rm-sel").textContent = on.length ? `Remove ${on.length} selected` : "Remove selected"; }
      if ($("#sel-count")) $("#sel-count").textContent = on.length ? `${on.length} of ${boxes.length} picked` : "";
      if ($("#sel-all")) { $("#sel-all").checked = on.length === boxes.length && boxes.length > 0; $("#sel-all").indeterminate = on.length > 0 && on.length < boxes.length; }
      boxes.forEach((b) => b.closest(".addon-row").classList.toggle("picked", b.checked));
    };
    boxes.forEach((b) => (b.onchange = sync));
    if ($("#sel-all")) $("#sel-all").onchange = (e) => { boxes.forEach((b) => (b.checked = e.target.checked)); sync(); };
    const removeIds = async (ids, names) => {
      const what = ids.length === 1 ? names[0] : `${ids.length} add-ons`;
      const list = ids.length > 1 ? ` (${names.slice(0, 6).join(", ")}${names.length > 6 ? ", and more" : ""})` : "";
      if (!(await confirmBox("Remove " + what + "?", "They're taken off the server" + list + ". Restart the server afterwards.", "Remove"))) return;
      await run(() => api("POST", `/servers/${s.id}/addons/remove`, { ids }), ids.length === 1 ? "Removed" : `Removed ${ids.length} add-ons`); drawInstalled();
    };
    if ($("#rm-sel")) $("#rm-sel").onclick = () => { const on = boxes.filter((b) => b.checked); removeIds(on.map((b) => b.value), on.map((b) => b.dataset.name)); };
    $$("[data-uninstall]").forEach((b) => (b.onclick = (e) => { e.preventDefault(); removeIds([b.dataset.uninstall], [b.dataset.name]); }));
  };
  let offset = 0;
  const search = async (append = false) => {
    const source = f.source.value, kind = f.kind.value;
    if (!append) offset = 0;
    const res = await run(() => api("GET", `/servers/${s.id}/addons/search?source=${source}&q=${enc(f.q.value)}&kind=${kind}&offset=${offset}`));
    if (!res) return;
    const html = res.items.map((i) => `<div class="store-item">
        ${i.icon ? `<img src="${esc(i.icon)}" alt="" loading="lazy" referrerpolicy="no-referrer">` : phIcon(i.title, "ph")}
        <div class="body"><div class="title"><a href="${esc(i.url)}" target="_blank" rel="noopener">${esc(i.title)}</a></div>
          <div class="muted small">by ${esc(i.author)}${i.downloads ? " &middot; " + Number(i.downloads).toLocaleString() + " downloads" : ""}</div>
          <div class="desc">${esc(i.description)}</div>
          <div class="foot"><span class="badge">${esc(sources.find((x) => x.id === source).label)}</span>${i.external ? `<a class="btn btn-sm btn-primary" href="${esc(i.url)}" target="_blank" rel="noopener">Open &#8599;</a>` : `<button class="btn-sm btn-primary" data-inst="${esc(i.id)}">Install</button>`}</div></div></div>`).join("");
    if (append) $("#results").insertAdjacentHTML("beforeend", html); else $("#results").innerHTML = html || `<div class="empty">Nothing found.</div>`;
    offset += res.items.length;
    $("#more").innerHTML = res.total > offset && res.items.length ? `<button id="more-btn">Load more</button>` : "";
    if ($("#more-btn")) $("#more-btn").onclick = () => search(true);
    $$("[data-inst]").forEach((b) => (b.onclick = async () => {
      b.disabled = true; b.textContent = "Installing...";
      const r = await run(() => api("POST", `/servers/${s.id}/addons/install`, { id: b.dataset.inst, kind, source: source === "catalog" ? "" : source }));
      if (r) { toast("Installed " + r.installed.join(", ") + ". " + (r.hint || "Restart the server to load it.")); b.textContent = "Installed"; drawInstalled(); }
      else { b.disabled = false; b.textContent = "Install"; }
    }));
  };
  f.onsubmit = (e) => { e.preventDefault(); search(); };
  f.source.onchange = pickSource;
  f.kind.onchange = () => search();
  $("#a-up").onchange = async (e) => {
    if (!(await fitsDisk(s, e.target.files))) return;
    const fd = new FormData(); for (const x of e.target.files) fd.append("file", x, x.name);
    const r = await run(() => api("POST", `/servers/${s.id}/addons/upload`, fd));
    if (r) { toast("Installed " + r.installed.join(", ") + ". " + (r.hint || "Restart the server to load it.")); showView("installed"); }
    e.target.value = ""; drawInstalled();
  };
  drawInstalled().catch((e) => toast(e.message, true));
  pickSource();
}

async function tabUpdate(s) {
  const java = s.edition === "java";
  const canDownload = s.flavor !== "custom";
  let versions = [];
  if (s.flavor === "pumpkin") versions = ["nightly"];
  else if (java && canDownload) { try { versions = (await api("GET", "/versions/" + s.flavor)).versions; } catch (e) { toast(e.message, true); } }
  $("#tab").innerHTML = `
    <div class="card"><h2>Installed</h2>
      <div class="kv"><div><span>Edition</span>${esc(s.edition)}</div><div><span>Type</span>${esc(s.flavor_label)}</div><div><span>Version</span>${esc(s.flavor === "custom" ? "your own jar" : s.version)}</div></div></div>
    ${canDownload ? `<div class="card"><h2>${s.flavor === "waterdogpe" ? "Get the newest WaterdogPE" : isPhp(s) ? `Get the newest ${esc(s.flavor_label)}` : java ? "Change version" : "Get the newest Bedrock server"}</h2>
      <p class="muted small">Rusty Panel Pro downloads the server for you. Worlds and settings stay. Stop the server and make a backup first.${java ? " Going back to an older version can break a world." : ""}</p>
      <div class="row">${versions.length ? `<select id="upd-v" style="width:auto"><option value="latest">Latest</option>${versions.slice(0, 120).map((v) => `<option ${v === s.version ? "selected" : ""}>${esc(v)}</option>`).join("")}</select>` : ""}
      <button class="btn-yellow" id="upd">${java ? "Install this version" : "Download and install latest"}</button></div></div>` : ""}
    ${isPhp(s) ? "" : `<div class="card"><h2>Upload server files yourself</h2>
      <p class="muted small">${java
        ? (s.flavor === "pumpkin" ? "Pumpkin is a program, not a jar, so it can only be installed with the button above." : "Upload a server .jar you trust. It's saved as server.jar.")
        : `If the download doesn't work, get the <b>Ubuntu (Linux)</b> server zip from <a href="https://www.minecraft.net/en-us/download/server/bedrock" target="_blank" rel="noopener">minecraft.net</a> and upload it here. Your worlds, server.properties, allowlist and permissions are kept.`}</p>
      <label class="btn btn-primary" style="margin:0">Choose ${java ? ".jar" : ".zip"} file<input type="file" id="upd-file" hidden accept="${java ? ".jar" : ".zip"}"></label>
      <span class="muted small" id="upd-msg"></span></div>`}`;
  if ($("#upd")) $("#upd").onclick = async () => {
    const v = $("#upd-v") ? $("#upd-v").value : "latest";
    const num = (x) => String(x).split(".").map((n) => parseInt(n, 10) || 0);
    const older = (a, b) => { const x = num(a), y = num(b); for (let i = 0; i < Math.max(x.length, y.length); i++) { if ((x[i] || 0) !== (y[i] || 0)) return (x[i] || 0) < (y[i] || 0); } return false; };
    const down = java && v !== "latest" && s.version && older(v, s.version);
    const crossNote = s.flavor === "crossplay" && v === "latest" ? " Rusty Panel Pro also gets the newest Geyser, Floodgate, ViaVersion and ViaBackwards." : "";
    if (!(await confirmBox("Install " + (v === "latest" ? "the latest version" : v) + "?", down
      ? `${v} is older than ${s.version}. Minecraft can't open a world made in a newer version, so the world may not load or may break. Back it up first, or make a new server.`
      : "The server software is replaced. Worlds and settings stay." + crossNote, "Install", down))) return;
    if (await run(() => api("POST", `/servers/${s.id}/reinstall`, { version: v }), "Installing. Watch the Terminal tab.")) location.hash = `#/server/${s.id}/terminal`;
  };
  if ($("#upd-file")) $("#upd-file").onchange = async (e) => {
    const file = e.target.files[0]; if (!file || !(await fitsDisk(s, [file]))) return;
    const fd = new FormData(); fd.append("file", file, file.name);
    $("#upd-msg").textContent = "Uploading " + file.name + "...";
    const r = await run(() => api("POST", `/servers/${s.id}/install-upload`, fd), "Server files installed");
    $("#upd-msg").textContent = "";
    if (r) pageServer(s.id, "update");
  };
}

async function tabConfig(s) {
  const java = s.edition === "java";
  const [{ properties: props }, r, owner] = await Promise.all([api("GET", `/servers/${s.id}/properties`), roomFor(s), ownerField(s.owner)]);
  const usesProps = !["pumpkin", "velocity", "waterdogpe"].includes(s.flavor), runsJava = java && s.flavor !== "pumpkin";
  const extra = `<div class="form-grid">
      ${s.bedrock_port || ["crossplay", "pumpkin"].includes(s.flavor) ? field("bedrock_port", "Bedrock port", "UDP, for Bedrock players", s.bedrock_port, 'type="number" min="1024" max="65535"') : ""}
      ${java ? "" : field("public_ip", "Public address", "- only if players far away can't join: this computer's address as others reach it", s.public_ip || "", 'placeholder="Leave it empty for most setups" class="mono"')}
      ${runsJava ? `<label><span><b>Java version</b> &nbsp;- Auto picks the one this Minecraft version needs</span><select name="java_version"><option value="auto">Auto (Java ${s.java_auto})</option>${[25, 21, 17, 11, 8].map((v) => `<option value="${v}">Java ${v}</option>`).join("")}</select></label>${field("java_args", "Extra Java options", "", s.java_args, 'placeholder="-XX:+UseG1GC" class="mono"')}` : ""}</div>`;
  $("#tab").innerHTML = `
    ${s.flavor === "waterdogpe" ? `<div class="card" id="wd-settings"><h2>WaterdogPE settings</h2><div class="muted small">Loading...</div></div>` : ""}
    ${isProxy(s) ? `<div class="card" id="proxy-opts"><h2>Servers behind this proxy</h2><div class="muted small">Loading...</div></div>` : ""}
    ${s.flavor === "waterdogpe" ? `<div class="card" id="wd-plugins"><h2>Plugins</h2><div class="muted small">Loading...</div></div>` : ""}
    ${commonConfig(s, r, owner, s.flavor === "waterdogpe" ? "- UDP and TCP. It also uses the next one." : java ? "- TCP" : "- UDP and TCP. It also uses the next one.", extra)}
    ${s.flavor === "bedrock" ? `<div class="card" id="world-opts"><h2>World options</h2><div class="muted small">Loading...</div></div>` : ""}
    ${usesProps ? `<div class="card"><div class="card-head"><h2>Game rules (server.properties)</h2><div class="row"><button class="btn-sm" id="p-add">Add setting</button><button class="btn-primary btn-sm" id="p-save">Save</button></div></div>
      ${props.length ? "" : `<div class="muted small">The server writes this file the first time it starts.</div>`}
      <div class="table-wrap"><table><tbody id="props">${props.map(([k, v]) => propRow(k, v)).join("")}</tbody></table></div></div>`
      : s.flavor === "waterdogpe" ? `<div class="card" id="wd-file"><h2>Settings file (config.yml)</h2><div class="muted small">Loading...</div></div>`
      : `<div class="card"><h2>Settings file</h2><p class="muted small">${s.flavor === "pumpkin" ? "Pumpkin keeps its settings in pumpkin.toml" : "Velocity keeps its settings in velocity.toml"}. Open it in Files to change it. The panel sets the port for you${s.flavor === "velocity" ? ", and the servers behind the proxy when you pick them above" : ""}.</p></div>`}`;
  // The delete box belongs at the very end.
  const del = $("#tab .card.danger"); if (del) $("#tab").appendChild(del);
  if (s.flavor === "bedrock") drawWorldOptions(s);
  if (isProxy(s)) drawProxyOptions(s);
  if (s.flavor === "waterdogpe") { drawWaterdogSettings(s); drawProxyPlugins(s); drawWaterdogFile(s); }
  const f = $("#cfg");
  if (f.java_version) f.java_version.value = [25, 21, 17, 11, 8].includes(Number(s.java_version)) ? s.java_version : "auto";
  bindCommon(s, r, (f, num) => ({ ...(f.public_ip ? { public_ip: f.public_ip.value } : {}), ...(f.bedrock_port ? { bedrock_port: num("bedrock_port") } : {}), ...(f.java_version ? { java_version: f.java_version.value, java_args: f.java_args.value } : {}) }));
  const bindRows = () => $$("[data-prm]").forEach((b) => (b.onclick = () => b.closest("tr").remove()));
  bindRows();
  if ($("#p-add")) $("#p-add").onclick = () => { $("#props").insertAdjacentHTML("beforeend", propRow("", "")); bindRows(); };
  if ($("#p-save")) $("#p-save").onclick = async () => {
    const pairs = $$("#props tr").map((tr) => [$("input.k", tr).value.trim(), $("input.v", tr).value]).filter(([k]) => k);
    await run(() => api("PUT", `/servers/${s.id}/properties`, { properties: pairs }), "Saved. Restart the server to use the new settings.");
  };
}

// A game from an extension: its script gets the newest version.
function tabGameUpdate(s) {
  $("#tab").innerHTML = `<div class="card"><h2>Update ${esc(s.flavor_label)}</h2><p class="muted small">Gets the newest version of the game. The world and settings stay. Make a backup first, to be safe. The server has to be stopped.</p>
    <button class="btn-primary" id="upd" ${s.game_missing ? "disabled" : ""}>${ico("down")} Get the newest version</button></div>`;
  $("#upd").onclick = async () => { if (await run(() => api("POST", `/servers/${s.id}/reinstall`, {}), "Getting it. Watch the Terminal.")) location.hash = `#/server/${s.id}/terminal`; };
}

// ---------- bots: variables, setup, config ----------
async function tabVariables(s) {
  const { variables } = await api("GET", `/servers/${s.id}/variables`);
  const row = (v) => `<tr data-old="${esc(v.name)}" data-secret="${v.secret ? 1 : ""}"><td style="width:34%"><input class="k mono" value="${esc(v.name)}" placeholder="DISCORD_TOKEN" autocomplete="off"></td>
    <td><input class="v mono" type="${v.secret ? "password" : "text"}" value="${esc(v.value)}" placeholder="${v.secret && v.set ? "Saved and hidden. Type a new one to change it." : v.secret ? "Paste it here" : ""}" autocomplete="new-password"></td>
    <td style="width:110px"><label class="check" style="margin:0"><input type="checkbox" class="s" ${v.secret ? "checked" : ""}> <span style="margin:0">Secret</span></label></td>
    <td class="actions"><button type="button" class="btn-sm" data-vrm title="Remove">&times;</button></td></tr>`;
  $("#tab").innerHTML = `<div class="card"><div class="card-head"><h2>Variables</h2><div class="row"><button class="btn-sm" id="v-add">Add variable</button><button class="btn-primary btn-sm" id="v-save">Save</button></div></div>
    <p class="muted small">Settings your bot reads from its environment, like its token. A secret is never shown again, is hidden in the Terminal, and isn't in the bot's files or backups. Anyone who may change this bot's files could still make the bot show it.</p>
    <div class="table-wrap"><table><tbody id="vars">${variables.map(row).join("")}</tbody></table></div>
    <p class="muted small" style="margin:8px 0 0">In Python: <span class="mono">os.environ["DISCORD_TOKEN"]</span>. In Node.js: <span class="mono">process.env.DISCORD_TOKEN</span>. In Rust: <span class="mono">std::env::var("DISCORD_TOKEN")</span>.</p></div>`;
  const bind = () => {
    $$("[data-vrm]").forEach((b) => (b.onclick = () => b.closest("tr").remove()));
    $$("#vars .s").forEach((c) => (c.onchange = () => ($("input.v", c.closest("tr")).type = c.checked ? "password" : "text")));
  };
  bind();
  $("#v-add").onclick = () => { $("#vars").insertAdjacentHTML("beforeend", row({ name: "", value: "", secret: true, set: false })); bind(); };
  $("#v-save").onclick = async () => {
    const list = $$("#vars tr").map((tr) => {
      const name = $("input.k", tr).value.trim(), value = $("input.v", tr).value;
      const v = { name, secret: $("input.s", tr).checked };
      // An untouched secret isn't sent, so its saved value stays.
      if (value || !tr.dataset.secret || tr.dataset.old !== name) v.value = value;
      return v;
    }).filter((v) => v.name);
    if (await run(() => api("PUT", `/servers/${s.id}/variables`, { variables: list }), "Saved. Restart the bot to use them.")) tabVariables(s);
  };
}

async function tabSetup(s) {
  const picks = ["node", "go"].includes(s.flavor);
  const versions = picks ? ((await run(() => api("GET", "/versions/" + s.flavor))) || { versions: [] }).versions : [];
  const again = { python: "Rusty Panel Pro installs requirements.txt when it changes. This does it again from nothing.", node: "Rusty Panel Pro installs package.json when it changes. This does it again, and changes the Node.js version if you pick another.",
    rust: "Rusty Panel Pro builds the bot at every start. This gets the newest stable Rust first.", go: "Rusty Panel Pro builds the bot at every start. This gets its libraries again, and changes the Go version if you pick another." }[s.flavor];
  $("#tab").innerHTML = `<div class="card"><h2>Upload your bot</h2>
      <p class="muted small">Pick a .zip of your bot's folder, or its files. Files with the same name are replaced; the others stay, like your bot's database. Leave out node_modules, .venv and target: Rusty Panel Pro makes them.</p>
      <label class="btn btn-primary" style="margin:0">Choose files<input type="file" id="bot-up" hidden multiple></label></div>
    ${again ? `<div class="card"><h2>Set up again</h2><p class="muted small">${again}</p>
      <div class="row">${versions.length ? `<select id="bot-v" style="width:auto">${(versions.includes(s.version) || !s.version ? versions : [s.version, ...versions]).map((v) => `<option ${v === s.version ? "selected" : ""}>${esc(v)}</option>`).join("")}</select>` : ""}
      <button class="btn-yellow" id="bot-again">Set up again</button></div></div>` : ""}`;
  const go = () => (location.hash = `#/server/${s.id}/terminal`);
  $("#bot-up").onchange = async (e) => { if (e.target.files.length && (await run(() => uploadBot(s, e.target.files), "Uploaded. Watch the Terminal."))) go(); };
  if ($("#bot-again")) $("#bot-again").onclick = async () => { if (await run(() => api("POST", `/servers/${s.id}/reinstall`, { version: $("#bot-v") ? $("#bot-v").value : "" }), "Setting it up. Watch the Terminal.")) go(); };
}

async function tabBotConfig(s) {
  const [r, owner] = await Promise.all([roomFor(s), ownerField(s.owner)]);
  const jar = s.flavor === "jar";
  const extra = `<div class="form-grid">${field("bot_main", "Main file", "- the file that starts. Leave it empty to let the panel find it.", s.bot_main, 'class="mono" placeholder="Found for you"')}
    ${jar ? `<label><span><b>Java version</b></span><select name="java_version"><option value="auto">Auto (Java ${s.java_auto})</option>${[25, 21, 17, 11, 8].map((v) => `<option value="${v}">Java ${v}</option>`).join("")}</select></label>${field("java_args", "Extra Java options", "", s.java_args, 'class="mono"')}` : ""}</div>`;
  $("#tab").innerHTML = commonConfig(s, r, owner, "", extra);
  const f = $("#cfg");
  if (jar) f.java_version.value = s.java_version === "system" ? "auto" : s.java_version || "auto";
  bindCommon(s, r, (f) => ({ bot_main: f.bot_main.value, ...(jar ? { java_version: f.java_version.value, java_args: f.java_args.value } : {}) }));
}

// ---------- Discord link ----------
async function tabDiscord(s) {
  let last = "";
  const draw = async (force) => {
    const d = await api("GET", "/discord");
    // Redraw only when something changed, so a half-filled form isn't lost.
    const now = JSON.stringify(d);
    if (now === last && !force) return;
    last = now;
    const l = s.discord;
    const bedrockChat = s.edition === "bedrock" && s.flavor === "bedrock";
    const proxy = ["velocity", "waterdogpe"].includes(s.flavor);
    const linked = d.guilds.some((g) => g.channels.length);
    const tokenForm = `<form class="row" id="dc-token"><input name="token" type="password" autocomplete="off" placeholder="Paste the bot token" class="grow" style="width:auto" required><button class="btn-primary">Save token</button></form>`;
    const steps = `<ol class="small" style="margin:8px 0 12px;padding-left:20px;line-height:1.7">
        <li>Open the <a href="https://discord.com/developers/applications" target="_blank" rel="noopener">Discord Developer Portal</a> and press <b>New Application</b>. Its name is what people see.</li>
        <li>Open <b>Bot</b> on the left and turn on <b>Message Content Intent</b>, so chat can go from Discord to the game.</li>
        <li>On the same page press <b>Reset Token</b>, copy the token and paste it here.</li></ol>`;
    const word = { on: `Signed in as <b>${esc(d.bot_name)}</b>`, connecting: `Connecting to Discord...${d.error ? ` <span class="muted">(${esc(d.error)})</span>` : ""}`, error: esc(d.error), off: "" }[d.state] || "";
    $("#tab").innerHTML = `<div class="card"><h2>Your Discord bot</h2>
        ${d.token_set
          ? `<p class="small ${d.state === "error" ? "st-stopped" : ""}" style="margin:0 0 10px">${word}</p>
             <div class="row"><button class="btn-sm" id="dc-again">Try again</button>${d.invite ? `<a class="btn btn-sm ${linked ? "" : "btn-primary"}" href="${esc(d.invite)}" target="_blank" rel="noopener">Add the bot to your Discord server &#8599;</a>` : ""}<button class="btn-sm" id="dc-new">Use another token</button><button class="btn-sm btn-red" id="dc-rm">Remove</button></div>
             <div id="dc-newform" style="display:none;margin-top:12px">${steps}${tokenForm}</div>`
          : `<p class="muted small" style="margin:0">Link this server with your own Discord: chat goes both ways, and Discord shows who joins and when the server starts, stops or crashes. The panel talks to Discord itself; nothing else is needed. One bot works for all your servers.</p>${steps}${tokenForm}`}
        </div>
      ${d.token_set && d.state !== "error" ? `<div class="card"><h2>Link ${esc(s.name)} to a channel</h2>
        ${linked ? `<form id="dc-link"><label><span>Channel</span><select name="channel" required>${l && !d.guilds.some((g) => g.channels.some((c) => c.id === l.channel_id)) ? `<option value="">${esc(l.channel_name)} (the bot can't see it now)</option>` : ""}
            ${d.guilds.map((g) => `<optgroup label="${esc(g.name)}">${g.channels.map((c) => `<option value="${esc(c.id)}" ${l && l.channel_id === c.id ? "selected" : ""}>#${esc(c.name)}</option>`).join("")}</optgroup>`).join("")}</select></label>
          ${proxy ? "" : [["chat_to_discord", bedrockChat ? "Show game chat in Discord (Mojang's Bedrock server doesn't tell the panel what players write, so nothing comes through)" : "Show game chat in Discord", !bedrockChat], ["chat_to_game", "Show Discord messages in the game", true]].map(([k, t, on]) => `<label class="switch-row"><input type="checkbox" name="${k}" ${(l ? l[k] : on) && !(bedrockChat && k === "chat_to_discord") ? "checked" : ""} ${bedrockChat && k === "chat_to_discord" ? "disabled" : ""}><span class="switch"></span>${t}</label>`).join("")}
          ${[["joins", "Say when players join and leave"], ["status", "Say when the server starts, stops or crashes"]].map(([k, t]) => `<label class="switch-row"><input type="checkbox" name="${k}" ${!l || l[k] ? "checked" : ""}><span class="switch"></span>${t}</label>`).join("")}
          ${proxy ? `<p class="muted small">Link the servers behind the proxy for chat. The proxy itself has none.</p>` : `<p class="muted small">In the channel, <span class="mono">!status</span> shows if the server is on and who's playing. Several servers can share a channel.</p>`}
          <div class="row"><button class="btn-primary">${l ? "Save" : "Link"}</button>${l ? `<button type="button" id="dc-test">Send a test message</button><button type="button" class="btn-red" id="dc-un">Unlink</button>` : ""}</div>
          ${l && d.failed[l.channel_id] ? `<div class="note warn small" style="margin:12px 0 0">${esc(d.failed[l.channel_id])}</div>` : ""}</form>`
          : `<p class="muted small" style="margin:0">${d.state === "on" ? "The bot isn't in a Discord server yet. Press <b>Add the bot to your Discord server</b> above, pick your server, and its channels show up here." : "Waiting for Discord..."}</p>`}</div>` : ""}`;
    const save = async (body, ok) => { if (await run(() => api("PUT", "/discord", body), ok)) setTimeout(() => draw(true), 1200); };
    if ($("#dc-token")) $("#dc-token").onsubmit = (e) => { e.preventDefault(); save({ token: e.target.token.value.trim() }, "Token saved"); };
    if ($("#dc-again")) $("#dc-again").onclick = () => save({}, "Trying again");
    if ($("#dc-new")) $("#dc-new").onclick = () => ($("#dc-newform").style.display = "");
    if ($("#dc-rm")) $("#dc-rm").onclick = async () => { if (await confirmBox("Remove the Discord bot?", "All servers stop talking to Discord. Their links are kept for when you add a token again.", "Remove")) save({ token: "" }, "Removed"); };
    if ($("#dc-link")) $("#dc-link").onsubmit = async (e) => {
      e.preventDefault();
      const f = e.target, on = (k) => (f[k] ? f[k].checked : false);
      const r = await run(() => api("PUT", `/servers/${s.id}/discord`, { channel_id: f.channel.value, chat_to_discord: on("chat_to_discord"), chat_to_game: on("chat_to_game"), joins: on("joins"), status: on("status") }), "Linked");
      if (r) { s.discord = r; draw(true); }
    };
    if ($("#dc-test")) $("#dc-test").onclick = async () => { await run(() => api("POST", `/servers/${s.id}/discord/test`), "Sent. Look in your Discord channel."); draw(); };
    if ($("#dc-un")) $("#dc-un").onclick = async () => { if (await run(() => api("DELETE", `/servers/${s.id}/discord`), "Unlinked")) { s.discord = null; draw(true); } };
  };
  await draw();
  every(3000, () => { if (!document.activeElement || !document.activeElement.closest("#dc-token, #dc-link")) draw().catch(() => {}); });
}

// ---------- schedules ----------
const ACTIONS = { restart: "Restart", start: "Start", stop: "Stop", command: "Send command", backup: "Back up" };
const unitWord = (n, u) => `${n} ${n === 1 ? u.replace(/s$/, "") : u}`;
const fmtEvery = (j) => (j.once ? "One time" : `Every ${unitWord(j.every, j.unit)}`);
const PRESETS = [
  { label: "Restart every 24 hours", name: "Daily restart", action: "restart", every: 24, unit: "hours", warn: true },
  { label: "Restart every 12 hours", name: "Restart every 12 hours", action: "restart", every: 12, unit: "hours", warn: true },
  { label: "Back up every day", name: "Daily backup", action: "backup", every: 1, unit: "days" },
  { label: "Back up every 6 hours", name: "Backup every 6 hours", action: "backup", every: 6, unit: "hours" },
  { label: "Stop in 5 minutes", name: "Stop in 5 minutes", action: "stop", every: 5, unit: "minutes", once: true, warn: true },
  { label: "Restart in 5 minutes", name: "Restart in 5 minutes", action: "restart", every: 5, unit: "minutes", once: true, warn: true },
  { label: "Stop in 1 hour", name: "Stop in 1 hour", action: "stop", every: 1, unit: "hours", once: true, warn: true },
  { label: "Start in 10 minutes", name: "Start in 10 minutes", action: "start", every: 10, unit: "minutes", once: true },
];

async function addPreset(s, p) {
  const { label, ...body } = p;
  return run(() => api("POST", `/servers/${s.id}/schedules`, { enabled: true, once: false, warn: false, command: "", ...body }), `${label}: set`);
}

/// The quick timer menu next to the power buttons.
async function timerMenu(s, after) {
  Object.assign(s, { idle: (await api("GET", "/servers/" + s.id)).idle });
  const m = modal(`<h2>Timers for ${esc(s.name)}</h2>
    <p class="muted small">Pick one. Repeating timers keep going until you turn them off in the Schedule tab. One-time timers run once. Restarts and stops warn players in chat 30 seconds before.</p>
    ${idleForm(s)}<div class="preset-grid">${PRESETS.map((p, i) => `<button class="preset ${p.once ? "once" : ""}" data-p="${i}"><b>${esc(p.label)}</b><span>${p.once ? "One time" : "Repeats"}</span></button>`).join("")}</div>
    <div class="modal-foot"><button data-close>Close</button><button class="btn-primary" id="custom-timer">Make your own...</button></div>`);
  bindIdle(s, () => { closeModal(); after && after(); });
  $$("[data-p]", m).forEach((b) => (b.onclick = async () => { if (await addPreset(s, PRESETS[Number(b.dataset.p)])) { closeModal(); after && after(); } }));
  $("#custom-timer", m).onclick = () => { closeModal(); scheduleModal(s, null, after || (() => {})); };
}

async function tabSchedule(s) {
  const { schedules } = await api("GET", `/servers/${s.id}/schedules`);
  Object.assign(s, { idle: (await api("GET", "/servers/" + s.id)).idle });
  $("#tab").innerHTML = `${s.idle && s.idle.can ? `<div class="card"><h2>Nobody on it</h2>${idleForm(s)}</div>` : ""}<div class="card"><div class="card-head"><h2>Quick timers</h2><span class="muted small">One click sets it up. Restarts and stops warn players 30 seconds before.</span></div>
    <div class="preset-grid">${PRESETS.map((p, i) => `<button class="preset ${p.once ? "once" : ""}" data-p="${i}"><b>${esc(p.label)}</b><span>${p.once ? "One time" : "Repeats"}</span></button>`).join("")}</div></div>
    <div class="card"><div class="card-head"><h2>Scheduled tasks</h2><button class="btn-primary" id="j-new">+ Create new schedule</button></div>
    ${schedules.length ? `<div class="table-wrap"><table><thead><tr><th>Enabled</th><th>Name</th><th>Action</th><th>Command</th><th>Interval</th><th>Next run</th><th></th></tr></thead><tbody>
    ${schedules.map((j) => `<tr><td><label class="switch-row" style="margin:0"><input type="checkbox" data-en="${j.id}" ${j.enabled ? "checked" : ""}><span class="switch"></span></label></td>
      <td><b>${esc(j.name)}</b></td><td>${esc(ACTIONS[j.action] || j.action)}</td><td class="mono small">${esc(j.action === "command" ? j.command : "-")}</td>
      <td>${esc(fmtEvery(j))}${j.warn ? ` <span class="badge" title="Warns players 30 seconds before">warns</span>` : ""}</td>
      <td class="muted">${j.enabled ? esc(fmtDate(j.next_run)) : j.once && j.last_run ? "Done " + esc(fmtDate(j.last_run)) : "Off"}</td>
      <td class="actions"><button class="btn-sm" data-runj="${j.id}">Run now</button> <button class="btn-sm" data-edj="${j.id}">Edit</button> <button class="btn-sm btn-red" data-delj="${j.id}" data-name="${esc(j.name)}">Delete</button></td></tr>`).join("")}
    </tbody></table></div>` : `<div class="empty">No schedules yet. A schedule can restart the server every few hours, make backups or send commands.</div>`}</div>`;
  const reload = () => tabSchedule(s);
  bindIdle(s, reload);
  $$("[data-p]").forEach((b) => (b.onclick = async () => { if (await addPreset(s, PRESETS[Number(b.dataset.p)])) reload(); }));
  $("#j-new").onclick = () => scheduleModal(s, null, reload);
  $$("[data-edj]").forEach((b) => (b.onclick = () => scheduleModal(s, schedules.find((j) => j.id === b.dataset.edj), reload)));
  $$("[data-en]").forEach((c) => (c.onchange = async () => {
    const j = schedules.find((x) => x.id === c.dataset.en);
    await run(() => api("PUT", `/servers/${s.id}/schedules/${j.id}`, { ...j, enabled: c.checked }), c.checked ? "Schedule on" : "Schedule off"); reload();
  }));
  $$("[data-runj]").forEach((b) => (b.onclick = async () => { await run(() => api("POST", `/servers/${s.id}/schedules/${b.dataset.runj}/run`), "Started. Watch the Terminal tab."); }));
  $$("[data-delj]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Delete " + b.dataset.name + "?", "The schedule stops and is removed.", "Delete"))) return;
    await run(() => api("DELETE", `/servers/${s.id}/schedules/${b.dataset.delj}`), "Deleted"); reload();
  }));
}

function scheduleModal(s, j, after) {
  const toLocal = (t) => { const d = new Date(t * 1000); d.setMinutes(d.getMinutes() - d.getTimezoneOffset()); return d.toISOString().slice(0, 16); };
  const m = modal(`<h2>${j ? "Edit schedule" : "New schedule"}</h2><form id="jf">
    <label><span>Name</span><input name="name" maxlength="60" required value="${esc(j ? j.name : "")}" placeholder="Nightly restart"></label>
    <div class="form-grid">
      <label><span>Action</span><select name="action">${Object.entries(ACTIONS).map(([k, v]) => `<option value="${k}">${v}</option>`).join("")}</select></label>
      <label><span>When</span><select name="once"><option value="0">Repeat every</option><option value="1">One time, in</option></select></label>
      <label><span id="every-label">Every</span><input name="every" type="number" min="1" max="10000" value="${j ? j.every : 8}" required></label>
      <label><span>Unit</span><select name="unit"><option value="minutes">Minutes</option><option value="hours">Hours</option><option value="days">Days</option></select></label>
    </div>
    <label id="cmd-wrap"><span>Command (one per line)</span><textarea name="command" rows="3" class="mono" placeholder="say Restart in 5 minutes">${esc(j ? j.command : "")}</textarea></label>
    <label><span>Or at this date and time (optional)</span><input name="first_run" type="datetime-local" value="${j && j.enabled ? toLocal(j.next_run) : ""}"></label>
    <label class="check" id="warn-wrap"><input type="checkbox" name="warn" ${j && j.warn ? "checked" : ""}> <span >Warn players in chat 30 seconds before</span></label>
    <label class="check"><input type="checkbox" name="enabled" ${!j || j.enabled ? "checked" : ""}> <span >On</span></label>
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">${j ? "Save" : "Create"}</button></div></form>`);
  const f = $("#jf", m);
  f.action.value = j ? j.action : "restart";
  f.unit.value = j ? j.unit : "hours";
  f.once.value = j && j.once ? "1" : "0";
  const showCmd = () => {
    $("#cmd-wrap", m).style.display = f.action.value === "command" ? "" : "none";
    $("#warn-wrap", m).style.display = ["restart", "stop"].includes(f.action.value) ? "" : "none";
    $("#every-label", m).textContent = f.once.value === "1" ? "In" : "Every";
  };
  f.action.onchange = showCmd; f.once.onchange = showCmd; showCmd();
  f.onsubmit = async (e) => {
    e.preventDefault();
    const body = { name: f.name.value, action: f.action.value, command: f.command.value, every: Number(f.every.value), unit: f.unit.value, enabled: f.enabled.checked, once: f.once.value === "1", warn: f.warn.checked };
    if (f.first_run.value) body.first_run = Math.floor(new Date(f.first_run.value).getTime() / 1000);
    const ok = j ? await run(() => api("PUT", `/servers/${s.id}/schedules/${j.id}`, body), "Saved") : await run(() => api("POST", `/servers/${s.id}/schedules`, body), "Schedule created");
    if (ok) { closeModal(); after(); }
  };
}

// ---------- metrics ----------
function lineChart(points, { unit = "", max = null, fmt = (v) => v.toFixed(0) } = {}) {
  const W = 640, H = 180, P = 34;
  if (points.length < 2) return `<div class="empty small">Not enough data yet. Rusty Panel Pro records every 30 seconds while the server runs.</div>`;
  const t0 = points[0][0], t1 = points[points.length - 1][0];
  const top = Math.max(max ?? 0, ...points.map((p) => p[1])) || 1;
  const x = (t) => P + ((t - t0) / Math.max(1, t1 - t0)) * (W - P - 8);
  const y = (v) => H - 20 - (v / top) * (H - 34);
  const path = points.map((p, i) => `${i ? "L" : "M"}${x(p[0]).toFixed(1)},${y(p[1]).toFixed(1)}`).join(" ");
  const area = `${path} L${x(t1).toFixed(1)},${H - 20} L${x(t0).toFixed(1)},${H - 20} Z`;
  const time = (t) => new Date(t * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return `<svg viewBox="0 0 ${W} ${H}" class="chart" role="img">
    ${[0, 0.5, 1].map((f) => `<line x1="${P}" x2="${W - 8}" y1="${y(top * f)}" y2="${y(top * f)}" class="grid-line"/><text x="${P - 6}" y="${y(top * f) + 4}" text-anchor="end" class="axis">${esc(fmt(top * f))}${unit}</text>`).join("")}
    <path d="${area}" class="chart-area"/><path d="${path}" class="chart-line"/>
    <text x="${P}" y="${H - 4}" class="axis">${time(t0)}</text><text x="${W - 8}" y="${H - 4}" text-anchor="end" class="axis">${time(t1)}</text></svg>`;
}

async function tabMetrics(s) {
  await drawMetrics(s, 1);
  every(30000, () => { if ($("#m-hours")) drawMetrics(s, Number($("#m-hours").value)).catch(() => {}); });
}

async function drawMetrics(s, hours) {
  const r = await api("GET", `/servers/${s.id}/metrics?hours=${hours}`);
  const pts = (k) => r.samples.map((x) => [x.t, x[k]]);
  const last = r.samples[r.samples.length - 1];
  $("#tab").innerHTML = `<div class="card"><div class="card-head"><h2>Metrics</h2>
      <select id="m-hours" style="width:auto"><option value="1">Last hour</option><option value="6">Last 6 hours</option><option value="24">Last 24 hours</option></select></div>
      <p class="muted small">Recorded every 30 seconds while the server runs. History starts again when the panel restarts.</p>
      <div class="charts">
        <div><h3>CPU ${last ? `<span class="muted">${last.cpu.toFixed(1)}%</span>` : ""}</h3>${lineChart(pts("cpu"), { unit: "%", max: 100 })}</div>
        <div><h3>Memory ${last ? `<span class="muted">${fmtBytes(last.mem)}</span>` : ""}</h3>${lineChart(r.samples.map((x) => [x.t, x.mem / 1048576]), { unit: " MB" })}</div>
        <div><h3>Players ${last ? `<span class="muted">${last.players}</span>` : ""}</h3>${lineChart(pts("players"), { max: 1, fmt: (v) => v.toFixed(v < 2 ? 1 : 0) })}</div>
      </div></div>`;
  $("#m-hours").value = String(hours);
  $("#m-hours").onchange = (e) => drawMetrics(s, Number(e.target.value));
}

// ---------- public status page ----------
async function pageStatus() {
  const r = await api("GET", "/status", undefined, { quiet401: true });
  $("#app").innerHTML = `<div class="center-page"><div style="width:100%;max-width:760px">
    <div class="brand" style="justify-content:center">${brandHtml()}</div>
    <div class="card"><h2>Server status</h2>
    ${r.servers.length ? `<table><thead><tr><th>Server</th><th>Status</th><th>Players</th><th>Version</th><th>Port</th></tr></thead><tbody>
      ${r.servers.map((x) => `<tr><td><b>${esc(x.name)}</b> <span class="muted small">${esc(EDITION[x.edition])}</span></td><td>${badge(x.status)}</td>
      <td>${x.edition === "bot" ? "-" : x.players}${x.max_players ? "/" + x.max_players : ""}</td><td>${esc(x.version)}</td><td class="mono">${x.port || "-"}${x.edition === "bedrock" ? "/udp" : ""}</td></tr>`).join("")}</tbody></table>`
      : `<div class="empty">No servers are shown here yet. An admin can turn this on in each server's Config.</div>`}
    </div><p class="muted small" style="text-align:center"><a href="#/login">Sign in</a></p></div>${footerHtml()}</div>`;
  setTimeout(() => { if (location.hash === "#/status") pageStatus(); }, 15000);
}

const propRow = (k, v) => `<tr><td style="width:40%"><input class="k mono" value="${esc(k)}" ${k === "server-port" ? "disabled title='Set the port in Panel settings'" : ""}></td>
  <td><input class="v mono" value="${esc(v)}" ${k === "server-port" ? "disabled" : ""}></td><td class="actions"><button class="btn-sm" data-prm title="Remove from the list (the file keeps it)">&times;</button></td></tr>`;

// ---------- extensions ----------
const EXT_STATUS = { running: ["running", "Running"], starting: ["starting", "Starting"], restarting: ["starting", "Restarting"], off: ["stopped", "Off"] };
const extIcon = (x) => (x.icon ? `<img class="addon-icon" src="/api/extensions/${esc(x.id)}/icon" alt="">` : phIcon(x.name, "addon-icon ph"));
const tick = (attrs, on, text) => `<label class="check"><input type="checkbox" ${attrs} ${on ? "checked" : ""}> <span >${esc(text)}</span></label>`;

async function drawExtensions() {
  const r = await api("GET", "/extensions");
  const box = $("#x-list"); if (!box) return;
  const row = (x) => {
    const [cls, word] = EXT_STATUS[x.status] || EXT_STATUS.off;
    const can = x.permissions.filter((p) => x.granted.includes(p.id)).map((p) => esc(p.name.toLowerCase())).join(", ");
    return `<div class="addon-row x-row" data-id="${esc(x.id)}">${extIcon(x)}<div class="addon-main">
        <div class="addon-name">${esc(x.name)} <span class="muted small">${esc(x.version)}${x.author ? " by " + esc(x.author) : ""}</span> <span class="badge ${cls}">${word}</span></div>
        <div class="addon-desc">${esc(x.description)}</div>
        <div class="muted small">Allowed: ${can || "nothing"}${x.memory ? ` &middot; ${fmtBytes(x.memory)}` : ""}</div>
        ${x.error ? `<div class="note warn small x-error-note">${esc(x.error)}</div>` : ""}</div>
      <label class="switch-row" style="margin:0" title="${x.enabled ? "Turn off" : "Turn on"}"><input type="checkbox" data-xon ${x.enabled ? "checked" : ""}><span class="switch"></span></label>
      <div class="row">${x.page && x.enabled ? `<a class="btn btn-sm" href="#/extension/${esc(x.id)}">Open</a>` : ""}<button class="btn-sm" data-xset>Settings</button><button class="btn-sm" data-xlog>Log</button><button class="btn-sm btn-quiet" data-xrm>Remove</button></div></div>`;
  };
  box.innerHTML = (r.off ? `<div class="note warn small">Extensions are off for the whole panel (RPP_EXTENSIONS=off).</div>` : "")
    + (r.extensions.length ? `<div class="addon-list">${r.extensions.map(row).join("")}</div>` : `<div class="empty">No panel extensions yet. Add one from the list below, or from a .zip.</div>`);
  $$("[data-id]", box).forEach((el) => {
    const x = r.extensions.find((e) => e.id === el.dataset.id);
    $("[data-xon]", el).onchange = async (e) => {
      const on = e.target.checked;
      await run(() => api("PUT", "/extensions/" + x.id, { enabled: on }), `${x.name} is ${on ? "on" : "off"}`);
      pageExtensions("panel");
    };
    $("[data-xset]", el).onclick = () => extSettings(x);
    $("[data-xlog]", el).onclick = () => extLog(x);
    $("[data-xrm]", el).onclick = async () => {
      if (!(await confirmBox("Remove " + x.name + "?", "Its settings and everything it saved are deleted too. To only stop it, turn it off instead.", "Remove"))) return;
      await run(() => api("DELETE", "/extensions/" + x.id), "Removed"); pageExtensions("panel");
    };
  });
}

// The permissions as tick boxes, and the servers the extension gets.
function extRights(permissions, granted, all, servers, fresh = []) {
  const perm = (p) => `<label class="x-perm"><input type="checkbox" name="perm" value="${esc(p.id)}" ${granted.includes(p.id) ? "checked" : ""}>
    <div><b>${esc(p.name)}</b>${p.risky ? ` <span class="tag x-risky">Only if you trust it</span>` : ""}${fresh.includes(p.id) ? ` <span class="tag">New</span>` : ""}
      <div class="muted small">${esc(p.note)}</div>${p.hosts.length ? `<div class="mono small">${p.hosts.map(esc).join(", ")}</div>` : ""}</div></label>`;
  return (permissions.length ? `<div class="x-perms">${permissions.map(perm).join("")}</div>` : `<div class="note small">It asks for nothing: it can't see your servers or use the internet.</div>`)
    + (permissions.some((p) => p.id !== "network") ? `<p style="margin:14px 0 6px"><b>On which servers?</b></p>${tick(`name="all"`, all, "All servers, also new ones")}
      <div class="x-servers">${state.servers.map((s) => tick(`name="srv" value="${esc(s.id)}"`, servers.includes(s.id), s.name)).join("")}</div>` : "")
    + `<div class="note warn small x-warn" style="display:none;margin:12px 0 0">It can read your console or files and also use the internet, so it could send what it reads to the websites above.</div>`;
}
function bindRights(m) {
  const all = $("[name=all]", m), warn = $(".x-warn", m);
  const ticked = (name) => $$(`[name=${name}]:checked`, m).map((c) => c.value);
  const show = () => {
    if (all) $(".x-servers", m).style.display = all.checked ? "none" : "";
    const on = ticked("perm");
    warn.style.display = on.includes("network") && (on.includes("files.read") || on.includes("console.read")) ? "" : "none";
  };
  $$("[name=perm],[name=all]", m).forEach((c) => c.addEventListener("change", show)); show();
  return () => ({ granted: ticked("perm"), all_servers: !!(all && all.checked), servers: ticked("srv") });
}

// What an uploaded extension is and wants, before anything of it runs.
function extReview(r) {
  const u = r.update, noName = "someone who gave no name";
  const m = modal(`<h2>${u ? "Update" : "Add"} ${esc(r.name)}?</h2>
    <p class="muted small" style="margin-top:-6px">${esc(r.id)} &middot; ${u && u.version ? esc(u.version) + " to " : ""}${esc(r.version)} &middot; ${r.author ? "by " + esc(r.author) : "no author given"}${r.website ? ` &middot; <a href="${esc(r.website)}" target="_blank" rel="noopener noreferrer">${esc(r.website)}</a>` : ""}</p>
    ${r.description ? `<p>${esc(r.description)}</p>` : ""}
    ${u && u.author !== null && u.author !== r.author ? `<div class="note warn small">The version you have is by ${esc(u.author || noName)}, and this one is by ${esc(r.author || noName)}. If you go on, it takes over the old one's settings, secrets and storage.</div>` : ""}
    <p style="margin:14px 0 6px"><b>It wants to:</b></p>
    ${extRights(r.permissions, u ? [...u.granted, ...u.new] : r.permissions.map((p) => p.id), u ? u.all_servers : true, u ? u.servers : [], u ? [...u.new, ...(u.new_hosts.length ? ["network"] : [])] : [])}
    <p class="muted small" style="margin-top:14px">Untick what you don't want to allow. Someone else wrote this and Rusty Panel Pro hasn't checked it, so only add extensions from people you trust. It never gets your users, passwords, API keys or tokens, and it can't change files.</p>
    <div class="modal-foot"><button data-close>Cancel</button><button class="btn-primary" id="x-ok">${u ? "Update" : "Add and turn on"}</button></div>`);
  const rights = bindRights(m);
  $("#x-ok", m).onclick = async () => {
    const x = await run(() => api("POST", "/extensions/install", { token: r.token, ...rights() }), `${r.name} ${u ? "updated" : "added"}`);
    if (!x) return;
    await pageExtensions("panel");
    if (!u && x.fields.length) extSettings(x);
  };
}

function extSettings(x) {
  const field = (f) => {
    const v = x.settings[f.key], n = `name="s:${esc(f.key)}"`;
    const label = `<b>${esc(f.label)}</b>${f.help ? ` &nbsp;${esc(f.help)}` : ""}`;
    if (f.type === "switch") return `<label class="switch-row"><input type="checkbox" ${n} ${v ? "checked" : ""}><span class="switch"></span><span style="margin:0">${label}</span></label>`;
    const input = f.type === "long" ? `<textarea ${n} rows="4">\n${esc(v)}</textarea>`
      : f.type === "choice" ? `<select ${n}>${f.options.map((o) => `<option ${o === v ? "selected" : ""} value="${esc(o)}">${esc(o)}</option>`).join("")}</select>`
      : f.type === "secret" ? `<input type="password" autocomplete="new-password" ${n} placeholder="${v.set ? "Saved. Type here to change it." : "Not set"}">`
      : `<input ${f.type === "number" ? `type="number" step="any"` : ""} ${n} value="${esc(v)}">`;
    return `<label><span>${label}</span>${input}</label>`;
  };
  const m = modal(`<h2>${esc(x.name)}</h2><form id="xf">
    ${x.fields.length ? x.fields.map(field).join("") : `<p class="muted small">This extension has no settings of its own.</p>`}
    <h3 style="margin-top:20px">What it may do</h3>${extRights(x.permissions, x.granted, x.all_servers, x.servers)}
    ${x.page ? `<h3 style="margin-top:20px">Its page</h3>${tick(`name="open"`, x.open_to_users, "Every user can open its page, not only admins")}` : ""}
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">Save</button></div></form>`);
  const rights = bindRights(m);
  $("#xf", m).onsubmit = async (e) => {
    e.preventDefault();
    const els = e.target.elements, settings = {};
    for (const f of x.fields) {
      const el = els["s:" + f.key];
      if (f.type === "secret" && !el.value) continue;
      settings[f.key] = f.type === "switch" ? el.checked : f.type === "number" ? Number(el.value) || 0 : el.value;
    }
    const body = { settings, ...rights() };
    if (x.page) body.open_to_users = els.open.checked;
    if (await run(() => api("PUT", "/extensions/" + x.id, body), "Saved")) pageExtensions("panel");
  };
}

async function extLog(x) {
  const m = modal(`<h2>${esc(x.name)}: log</h2><div class="console x-log" id="x-log"></div>
    <div class="modal-foot" style="margin-top:14px">${x.enabled ? `<button id="x-re">Restart it</button>` : ""}<button class="btn-primary" data-close>Close</button></div>`, { wide: true });
  const box = $("#x-log", m);
  let last = null;
  const draw = async () => {
    const { lines } = await api("GET", `/extensions/${x.id}/log`);
    const text = JSON.stringify(lines);
    if (text === last || !box.isConnected) return;
    const atEnd = last === null || box.scrollTop + box.clientHeight >= box.scrollHeight - 30;
    last = text;
    box.innerHTML = lines.map((l) => `<div class="x-${esc(l.level)}"><span class="muted">${esc(new Date(l.time * 1000).toLocaleTimeString())}</span> ${esc(l.text)}</div>`).join("") || `<div class="muted">Nothing yet.</div>`;
    if (atEnd) box.scrollTop = box.scrollHeight;
  };
  await run(draw);
  const timer = setInterval(() => (box.isConnected ? draw().catch(() => {}) : clearInterval(timer)), 2000);
  if ($("#x-re", m)) $("#x-re", m).onclick = () => run(() => api("POST", `/extensions/${x.id}/restart`), "Restarted");
}

// An extension's own page. It runs in a locked frame and can only send messages to this page,
// which passes them on to that one extension.
async function pageExtension(id) {
  await shell("ext:" + id, `<div class="x-from muted small" id="x-from"></div><iframe id="x-frame" class="x-frame" sandbox="allow-scripts allow-forms" referrerpolicy="no-referrer"></iframe>`);
  const x = state.extPages.find((p) => p.id === id);
  $("#crumb").textContent = x ? x.name : "Extension";
  const frame = $("#x-frame");
  if (!x) { $("#x-from").remove(); frame.outerHTML = `<div class="card"><div class="empty">This page isn't there. The extension may be off or removed.</div></div>`; return; }
  $("#x-from").textContent = `This page is from the extension ${x.name}${x.author ? " by " + x.author : ""}, not from Rusty Panel Pro. Don't type your panel password here.`;
  frame.title = x.name;
  const answer = (m) => frame.contentWindow && frame.contentWindow.postMessage({ rustyPanel: 1, ...m }, "*");
  let busy = 0;
  const listen = async (e) => {
    if (!frame.isConnected) return window.removeEventListener("message", listen);
    if (e.source !== frame.contentWindow || !e.data || e.data.rustyPanel !== 1) return;
    const m = e.data;
    if (m.t === "ready") answer({ t: "hello", user: { name: state.me.username, admin: isAdmin() } });
    else if (m.t === "size") frame.style.height = Math.min(20000, Math.max(200, Number(m.height) || 0)) + "px";
    else if (m.t === "toast") { if ($$("#toasts .toast").length < 4) toast(`${x.name}: ${String(m.text).slice(0, 200)}`, !!m.error); }
    else if (m.t === "call") {
      if (busy >= 20) return answer({ t: "answer", n: m.n, err: "Too many calls at once" });
      busy++;
      try { answer({ t: "answer", n: m.n, ok: (await api("POST", `/extensions/${id}/call`, { name: String(m.name), data: m.data ?? null })).ok }); }
      catch (err) { answer({ t: "answer", n: m.n, err: err.message }); }
      finally { busy--; }
    }
  };
  window.addEventListener("message", listen);
  frame.src = `/api/extensions/${id}/page`;
}

// ---------- account ----------
async function pageAccount() {
  const me = await api("GET", "/me");
  state.me = me;
  await shell("account", `<div class="grid-2">
    <div class="card"><h2>Change your password</h2><form id="pw">
    <label><span>Current password</span><input name="current" type="password" autocomplete="current-password" required></label>
    <label><span>New password</span><input name="new" type="password" autocomplete="new-password" minlength="8" required></label>
    <label><span>New password again</span><input name="new2" type="password" autocomplete="new-password" minlength="8" required></label>
    <button class="btn-primary">Change password</button></form></div>
    <div class="card"><h2>Your email</h2><form id="em"><p class="muted small">Only you and this panel's admins see it. The panel doesn't send any mail. You can sign in with it instead of your username.</p>
    <label><span>Email address</span><input name="email" type="email" autocomplete="email" maxlength="254" value="${esc(me.email)}" required></label>
    <label><span>Your password</span><input name="password" type="password" autocomplete="current-password" required></label>
    <button class="btn-primary">Save email</button></form></div>
    <div class="card"><h2>Two-factor sign-in</h2>
      ${me.two_factor
        ? `<div class="note small">On. Signing in asks for a code from your authenticator app.</div>
           <form id="tf-off" class="row"><input name="password" type="password" placeholder="Your password" autocomplete="current-password" class="grow" style="width:auto" required><button class="btn-red">Turn off</button></form>`
        : `<p class="muted small">Ask for a code from an app like Google Authenticator, Microsoft Authenticator or 2FAS when you sign in, so a stolen password isn't enough.</p>
           <button class="btn-primary" id="tf-on">Turn on two-factor sign-in</button>`}</div></div>
    <div class="card"><div class="card-head"><h2>API keys</h2><button class="btn-sm btn-primary" id="k-new">+ New key</button></div>
      <p class="muted small">A key lets a script or bot use the panel's API as you, by sending <span class="mono">Authorization: Bearer &lt;key&gt;</span>. It can do what you can, except change passwords, two-factor sign-in or keys.</p>
      <div id="k-list"></div></div>`);
  $("#crumb").textContent = "My account";
  $("#pw").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    if (f.new.value !== f.new2.value) return toast("The new passwords don't match", true);
    if (await run(() => api("POST", "/me/password", { current: f.current.value, new: f.new.value }), "Password changed")) f.reset();
  };
  $("#em").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    if (await run(() => api("POST", "/me/email", { email: f.email.value, password: f.password.value }), "Email saved")) pageAccount();
  };
  if ($("#tf-on")) $("#tf-on").onclick = twoFactorModal;
  if ($("#tf-off")) $("#tf-off").onsubmit = async (e) => {
    e.preventDefault();
    if (await run(() => api("POST", "/me/2fa/off", { password: e.target.password.value }), "Two-factor sign-in is off")) pageAccount();
  };
  const drawKeys = async () => {
    const { keys } = await api("GET", "/me/keys");
    $("#k-list").innerHTML = keys.length ? `<table><thead><tr><th>Name</th><th>Starts with</th><th>Made</th><th>Last used</th><th></th></tr></thead><tbody>
      ${keys.map((k) => `<tr><td>${esc(k.name)}</td><td class="mono">${esc(k.prefix)}…</td><td class="muted">${fmtDate(k.created)}</td><td class="muted">${k.last_used ? fmtDate(k.last_used) : "Never"}</td>
      <td class="actions"><button class="btn-sm btn-red" data-kdel="${k.id}">Delete</button></td></tr>`).join("")}</tbody></table>` : `<div class="empty">No API keys.</div>`;
    $$("[data-kdel]").forEach((b) => (b.onclick = async () => {
      if (!(await confirmBox("Delete this key?", "Anything that uses it stops working.", "Delete"))) return;
      if (await run(() => api("DELETE", "/me/keys/" + b.dataset.kdel), "Key deleted")) drawKeys();
    }));
  };
  drawKeys();
  $("#k-new").onclick = async () => {
    const name = await promptBox("New API key", "What is it for?", "My bot");
    if (name === null) return;
    const r = await run(() => api("POST", "/me/keys", { name }));
    if (!r) return;
    modal(`<h2>Your new API key</h2><p class="muted small">Copy it now. It isn't shown again.</p>
      <div class="row"><input class="mono grow" readonly value="${esc(r.key)}" id="k-val" style="width:auto"><button class="btn-sm" id="k-copy">Copy</button></div>
      <div class="modal-foot"><button class="btn-primary" data-close>Done</button></div>`);
    $("#k-copy").onclick = () => { $("#k-val").select(); navigator.clipboard?.writeText(r.key); toast("Copied"); };
    drawKeys();
  };
}

// ---------- two-factor setup ----------
async function twoFactorModal() {
  const r = await run(() => api("POST", "/me/2fa/start"));
  if (!r) return;
  const m = modal(`<h2>Turn on two-factor sign-in</h2>
    <p class="muted small">1. Scan this with your authenticator app, or type the key by hand.</p>
    <div class="qr">${r.qr}</div>
    <p class="mono small" style="word-break:break-all;text-align:center">${esc(r.secret)}</p>
    <p class="muted small">2. Type the 6-digit code the app shows.</p>
    <form id="tf"><input name="code" inputmode="numeric" autocomplete="one-time-code" placeholder="123456" required>
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">Turn on</button></div></form>`);
  $("#tf", m).onsubmit = async (e) => {
    e.preventDefault();
    const ok = await run(() => api("POST", "/me/2fa/confirm", { code: e.target.code.value }));
    if (!ok) return;
    modal(`<h2>Two-factor sign-in is on</h2>
      <p class="muted small">Keep these recovery codes somewhere safe. Each one signs you in once if you lose your phone. They aren't shown again.</p>
      <pre class="mono recovery">${ok.recovery_codes.map(esc).join("\n")}</pre>
      <div class="modal-foot"><button class="btn-sm" id="rc-copy">Copy</button><button class="btn-primary" data-close>I saved them</button></div>`);
    $("#rc-copy").onclick = () => { navigator.clipboard?.writeText(ok.recovery_codes.join("\n")); toast("Copied"); };
    pageAccount();
  };
}

// ---------- webhooks ----------
let WH_EVENTS = [];
async function drawWebhooks() {
  const r = await api("GET", "/webhooks");
  WH_EVENTS = r.events;
  const name = (id) => (WH_EVENTS.find((e) => e.id === id) || {}).name || id;
  $("#wh-list").innerHTML = r.webhooks.length ? `<table><thead><tr><th>Name</th><th>Sends to</th><th>Events</th><th>On</th><th></th></tr></thead><tbody>
    ${r.webhooks.map((h) => `<tr><td><b>${esc(h.name)}</b> <span class="muted small">${h.kind === "discord" ? "Discord" : "JSON"}</span></td><td class="mono small">${esc(h.url)}</td>
      <td class="small">${h.events.map((e) => esc(name(e))).join(", ")}${h.servers.length ? `<div class="muted">${h.servers.length} server${h.servers.length > 1 ? "s" : ""}</div>` : `<div class="muted">All servers</div>`}</td>
      <td><label class="switch"><input type="checkbox" data-won="${h.id}" ${h.enabled ? "checked" : ""}><span></span></label></td>
      <td class="actions"><button class="btn-sm" data-wtest="${h.id}">Test</button><button class="btn-sm" data-wedit="${h.id}">Edit</button><button class="btn-sm btn-red" data-wdel="${h.id}">Delete</button></td></tr>`).join("")}</tbody></table>`
    : `<div class="empty">No webhooks yet.</div>`;
  $$("[data-wtest]").forEach((b) => (b.onclick = () => run(() => api("POST", `/webhooks/${b.dataset.wtest}/test`), "Test message sent")));
  $$("[data-wedit]").forEach((b) => (b.onclick = () => webhookModal(r.webhooks.find((h) => h.id === b.dataset.wedit))));
  $$("[data-won]").forEach((c) => (c.onchange = () => run(() => api("PUT", "/webhooks/" + c.dataset.won, { enabled: c.checked }), c.checked ? "Webhook on" : "Webhook off")));
  $$("[data-wdel]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Delete this webhook?", "It stops getting messages.", "Delete"))) return;
    if (await run(() => api("DELETE", "/webhooks/" + b.dataset.wdel), "Webhook deleted")) drawWebhooks();
  }));
}
function webhookModal(h) {
  const m = modal(`<h2>${h ? "Edit webhook" : "Add a webhook"}</h2><form id="whf">
    <label><span>Name</span><input name="name" value="${esc(h ? h.name : "")}" placeholder="Discord #server-log"></label>
    <label><span>Webhook address${h ? " (leave empty to keep it)" : ""}</span><input name="url" placeholder="https://discord.com/api/webhooks/..." ${h ? "" : "required"} autocomplete="off"></label>
    <p class="muted small">In Discord: Server settings, Integrations, Webhooks, New webhook, Copy webhook URL.</p>
    <label><span>Format</span><select name="kind"><option value="">Pick by the address</option><option value="discord">Discord</option><option value="json">JSON (Slack, Mattermost, Home Assistant and others)</option></select></label>
    <span class="muted small">Send a message when</span>
    <div class="perm-grid">${WH_EVENTS.map((e) => `<label class="check"><input type="checkbox" name="ev" value="${e.id}" ${!h ? (["start", "stop", "crash"].includes(e.id) ? "checked" : "") : h.events.includes(e.id) ? "checked" : ""}> <span >${esc(e.name)}</span></label>`).join("")}</div>
    <span class="muted small">For these servers (none picked means all)</span>
    <div class="perm-grid">${state.servers.map((s) => `<label class="check"><input type="checkbox" name="sv" value="${s.id}" ${h && h.servers.includes(s.id) ? "checked" : ""}> <span >${esc(s.name)}</span></label>`).join("") || `<div class="muted small">No servers yet</div>`}</div>
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">${h ? "Save" : "Add webhook"}</button></div></form>`, { wide: true });
  const f = $("#whf", m);
  f.kind.value = h ? h.kind : "";
  f.onsubmit = async (e) => {
    e.preventDefault();
    const body = { name: f.name.value, kind: f.kind.value, events: $$("input[name=ev]:checked", f).map((c) => c.value), servers: $$("input[name=sv]:checked", f).map((c) => c.value) };
    if (f.url.value.trim()) body.url = f.url.value.trim();
    const ok = h ? await run(() => api("PUT", "/webhooks/" + h.id, body), "Saved") : await run(() => api("POST", "/webhooks", body), "Webhook added");
    if (ok) { closeModal(); drawWebhooks(); }
  };
}

// ---------- audit log ----------
async function pageAudit() {
  if (!isAdmin()) { location.hash = "#/"; return; }
  const { entries } = await api("GET", "/audit");
  await shell("audit", `<div class="card"><div class="card-head"><h2>Audit log</h2><input id="au-q" placeholder="Filter" style="width:220px"></div>
    <p class="muted small">Who did what in the panel, newest first (the last 500 changes).</p>
    <table><thead><tr><th>When</th><th>Who</th><th>What</th><th>Server</th><th>Details</th></tr></thead><tbody id="au-rows"></tbody></table></div>`);
  $("#crumb").textContent = "Audit log";
  const draw = () => {
    const q = $("#au-q").value.toLowerCase();
    const rows = entries.filter((e) => !q || [e.user, e.action, e.server, e.detail].join(" ").toLowerCase().includes(q));
    $("#au-rows").innerHTML = rows.map((e) => `<tr><td class="muted small">${fmtDate(e.time)}</td><td>${esc(e.user)}</td><td class="${e.action.startsWith("Failed") ? "st-stopped" : ""}">${esc(e.action)}</td><td>${esc(e.server)}</td><td class="mono small">${esc(e.detail)}</td></tr>`).join("") || `<tr><td colspan="5" class="empty">Nothing yet.</td></tr>`;
  };
  $("#au-q").oninput = draw;
  draw();
}

// ---------- import and clone ----------
async function importModal() {
  const m = modal(`<h2>Import a server</h2>
    <p class="muted small">Bring in a server you already have, like one from Crafty, with its worlds, plugins and settings.</p>
    <form id="imf">
      <label><span>Name</span><input name="name" required maxlength="60" placeholder="My survival world"></label>
      <div class="form-grid">
        <label><span>Edition</span><select name="edition"><option value="">Find out from the files</option><option value="java">Java</option><option value="bedrock">Bedrock</option></select></label>
        <label><span>Port</span><input name="port" type="number" min="1024" max="65535" placeholder="Pick for me"></label>
      </div>
      <div id="im-zip"><input type="file" name="file" accept=".zip" required><p class="muted small">Zip the server's folder (the one with server.properties in it) and pick the zip.</p></div>
      <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary" id="im-go">Import</button></div></form>`);
  const f = $("#imf", m);
  f.onsubmit = async (e) => {
    e.preventDefault();
    const fd = new FormData();
    fd.append("name", f.name.value); fd.append("edition", f.edition.value);
    if (f.port.value) fd.append("port", f.port.value);
    fd.append("file", f.file.files[0]);
    $("#im-go", m).disabled = true; $("#im-go", m).textContent = "Importing...";
    const r = await run(() => api("POST", "/import", fd), "Server imported");
    if (r) { closeModal(); location.hash = `#/server/${r.id}/terminal`; } else { $("#im-go", m).disabled = false; $("#im-go", m).textContent = "Import"; }
  };
}
async function cloneModal(s) {
  const name = await promptBox("Clone " + s.name, "Name of the copy", s.name + " (copy)");
  if (name === null) return;
  const r = await run(() => api("POST", `/servers/${s.id}/clone`, { name }), "Server cloned");
  if (r) location.hash = `#/server/${r.id}/terminal`;
}
