// Rusty Panel Pro: the pages around the servers. The server's own tabs are in app.js.
"use strict";

const WEBSITE = "https://rustypanel.vercel.app/";
const MB_STEP = 256;

// ---------- small drawings ----------
const ICONS = {
  home: '<path d="M4 11 12 4l8 7"/><path d="M6 10v9h12v-9"/>',
  users: '<circle cx="9" cy="8" r="3.5"/><path d="M3 19c0-3.5 2.7-5.5 6-5.5s6 2 6 5.5"/><path d="M16 5.2a3.5 3.5 0 0 1 0 5.6M18 14c1.9 .8 3 2.5 3 5"/>',
  puzzle: '<path d="M5 8h4V7a2 2 0 1 1 4 0v1h4v4h1a2 2 0 1 1 0 4h-1v4H5v-4h1a2 2 0 1 0 0-4H5z"/>',
  gear: '<circle cx="12" cy="12" r="3"/><path d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M18.4 5.6l-2.1 2.1M7.7 16.3l-2.1 2.1"/>',
  list: '<path d="M8 6h12M8 12h12M8 18h12"/><path d="M4 6h.01M4 12h.01M4 18h.01"/>',
  key: '<circle cx="8" cy="15" r="4"/><path d="m11 12 8-8M16 7l3 3"/>',
  card: '<rect x="3.5" y="6" width="17" height="12" rx="2"/><path d="M3.5 10h17M7 14.5h4"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  play: '<path d="M8 5v14l11-7z" fill="currentColor"/>',
  stop: '<rect x="6" y="6" width="12" height="12" rx="2" fill="currentColor"/>',
  again: '<path d="M19 12a7 7 0 1 1-2-5"/><path d="M19 4v4h-4"/>',
  menu: '<path d="M4 7h16M4 12h16M4 17h16"/>',
  book: '<path d="M5 5a2 2 0 0 1 2-2h12v16H7a2 2 0 0 0-2 2z"/><path d="M19 19v2H7"/>',
  clock: '<circle cx="12" cy="12" r="8"/><path d="M12 8v4l3 2"/>',
  net: '<circle cx="12" cy="5" r="2.5"/><circle cx="5" cy="18" r="2.5"/><circle cx="19" cy="18" r="2.5"/><path d="M12 7.5V12M12 12l-5.5 4M12 12l5.5 4"/>',
  down: '<path d="M12 4v11M7 11l5 5 5-5M5 20h14"/>',
  exit: '<path d="M10 4H5v16h5M14 8l4 4-4 4M18 12H9"/>',
};
const ico = (name, cls = "") => `<svg class="ico ${cls}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICONS[name] || ""}</svg>`;

// A box seen from a corner, in the kind's own colours. Games bring their own picture.
const CUBES = { java: ["#7fd08c", "#3f9d5a", "#2c7a44"], bedrock: ["#9fb6ff", "#5b78e0", "#3c55b4"], proxy: ["#ffd27a", "#e09a2f", "#b87418"], custom: ["#c9cedd", "#8a90a8", "#666c84"] };
const cube = (kind) => { const [a, b, c] = CUBES[kind] || CUBES.custom; return `<svg viewBox="0 0 48 48" class="kind-ico" aria-hidden="true"><path fill="${a}" d="M24 6 41 15 24 24 7 15z"/><path fill="${b}" d="M7 15 24 24v18L7 33z"/><path fill="${c}" d="M41 15 24 24v18l17-9z"/></svg>`; };
const botIcon = `<svg viewBox="0 0 48 48" class="kind-ico" aria-hidden="true"><path d="M24 6v6" stroke="#8fd6c8" stroke-width="3" stroke-linecap="round"/><rect x="9" y="12" width="30" height="26" rx="8" fill="#3aa792"/><circle cx="18" cy="24" r="3.5" fill="#fff"/><circle cx="30" cy="24" r="3.5" fill="#fff"/><path d="M18 31.5h12" stroke="#fff" stroke-width="2.5" stroke-linecap="round"/></svg>`;
const isProxy = (s) => ["velocity", "waterdogpe"].includes(s.flavor);
function kindIcon(s) {
  if (s.edition === "game") return s.game_missing ? phIcon(s.flavor, "kind-ico ph") : `<img class="kind-ico" src="/api/games/${esc(s.flavor)}/icon" alt="" data-ph="${esc(s.flavor_label)}">`;
  if (s.edition === "bot") return botIcon;
  return cube(isProxy(s) ? "proxy" : s.flavor === "custom" ? "custom" : s.edition);
}
// A game without a picture gets its first letters.
document.addEventListener("error", (e) => { const t = e.target; if (t.tagName === "IMG" && t.dataset.ph) t.outerHTML = phIcon(t.dataset.ph, t.className + " ph"); }, true);

const EDITION = { java: "Minecraft Java", bedrock: "Minecraft Bedrock", bot: "Bot", game: "Game" };
const kindText = (s) => (s.edition === "game" ? s.flavor_label : s.edition === "bot" ? langName(s) : `${s.flavor_label}${s.flavor === "custom" || !s.version ? "" : " " + s.version}`);
const STATUS = { running: "Online", starting: "Starting", stopping: "Stopping", installing: "Getting ready", stopped: "Offline" };
const gb = (mb) => (mb >= 1024 ? `${Math.round((mb / 1024) * 10) / 10} GB` : `${mb} MB`);
const coresText = (c) => (c ? `${Math.round(c) / 100} ${c === 100 ? "core" : "cores"}` : "No limit");

// "2 days", "5 hours", "12 minutes" until a time.
function untilText(t) {
  const s = Math.max(0, t - Date.now() / 1000), n = (v, w) => `${v} ${w}${v === 1 ? "" : "s"}`;
  return s >= 172800 ? n(Math.floor(s / 86400 + 0.05), "day") : s >= 5400 ? n(Math.round(s / 3600), "hour") : n(Math.max(1, Math.round(s / 60)), "minute");
}
const mine = (s) => isAdmin() || (state.me && s.owner === state.me.id);

// The line about renewing, for a card or a server's page. Empty when it never has to be.
function renewHtml(s) {
  if (!s.expires_at) return "";
  const over = s.expires_at * 1000 <= Date.now(), left = s.expires_at - Date.now() / 1000;
  const cls = over ? "over" : left < 86400 ? "soon" : "";
  const files = s.deleted_at ? (s.deleted_at * 1000 <= Date.now() ? "Its files are being deleted." : `<b>Its files are deleted on ${esc(fmtDate(s.deleted_at))}.</b>`) : over ? "Its files are kept." : "";
  if (s.owner_banned) return `<div class="renew">${ico("clock")}<span>Its owner is banned, so it can't start. Its time stands still.</span></div>`;
  // The company renews this one, like after a payment.
  const ours = !s.self_renew && !isAdmin(), ask = contactHtml() ? ` Ask ${contactHtml()}` : ` Ask ${esc(team())}`;
  const text = over ? `Time is up, so it's stopped. ${files}${ours ? ask + " to renew it." : ""}` : ours ? `Yours until ${esc(fmtDate(s.expires_at))}.${left < 259200 ? ask + " to renew it, or it stops." : ""}` : `Renew within ${esc(untilText(s.expires_at))}, or it stops.${s.deleted_at && left < 86400 ? " " + files : ""}`;
  return `<div class="renew ${cls}">${ico("clock")}<span>${text}</span>${mine(s) && !ours ? `<button class="btn-sm ${cls ? "btn-primary" : ""}" data-renew="${esc(s.id)}">Renew</button>` : ""}</div>`;
}
// About stopping with nobody on. The server's own page also says when that happens.
function idleHtml(s, page = false) {
  if (s.idle_stopped) return `<div class="renew">${ico("clock")}<span>Nobody was playing, so it stopped. Press Start to play again.</span></div>`;
  const i = s.idle;
  if (!i || i.after == null || s.status !== "running") return "";
  if (i.silent) return page ? `<div class="renew">${ico("clock")}<span>It can't say how many players are on, so it stays on.</span></div>` : "";
  // Counted down in whole minutes, so the page isn't drawn again every second.
  const left = i.left != null && !s.players.length ? plural(Math.max(1, Math.ceil(i.left / 60)), "minute") : "";
  return left ? `<div class="renew">${ico("clock")}<span>Nobody is on. It stops in ${left}.</span></div>` : page ? `<div class="muted small idle-line">It stops after ${plural(i.after, "minute")} with nobody on it.</div>` : "";
}
function bindRenew(root, after) {
  $$("[data-renew]", root).forEach((b) => (b.onclick = async () => {
    b.disabled = true;
    const r = await run(() => api("POST", `/servers/${b.dataset.renew}/renew`));
    if (r) toast(`Renewed. The next time is ${fmtDate(r.expires_at)}.`);
    after && after();
  }));
}

// ---------- look ----------
const DARK_THEMES = ["midnight", "slate", "forest", "grape", "amoled"];
function applyLook(look) {
  state.look = { ...state.look, ...look };
  const l = state.look, root = document.documentElement;
  const lightNow = window.matchMedia && matchMedia("(prefers-color-scheme: light)").matches;
  const theme = l.theme === "auto" ? (lightNow ? "light" : "midnight") : l.theme;
  root.dataset.theme = theme;
  root.dataset.dark = DARK_THEMES.includes(theme) ? "1" : "";
  root.dataset.corners = l.corners || "round";
  if (/^#[0-9a-f]{6}$/i.test(l.accent)) {
    root.style.setProperty("--accent", l.accent);
    root.style.setProperty("--accent-2", lighten(l.accent));
    // Dark letters on a light accent, so the buttons stay readable.
    const n = parseInt(l.accent.slice(1), 16);
    root.style.setProperty("--on-accent", (0.299 * (n >> 16) + 0.587 * ((n >> 8) & 255) + 0.114 * (n & 255)) > 140 ? "#1b1206" : "#fff");
  }
  let css = $("#own-css");
  if (!css) { css = document.createElement("style"); css.id = "own-css"; document.head.appendChild(css); }
  css.textContent = l.custom_css || "";
  const tab = $("link[rel=icon]");
  if (tab) { tab.href = brandIcon(); if (l.icon) tab.removeAttribute("type"); }
  document.title = l.panel_name;
}
if (window.matchMedia) matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => applyLook({}));
const brandIcon = () => (state.look.icon ? `/brand?v=${esc(state.look.icon_stamp)}` : "/rusty-panel-pro-icon.svg?v=1");
function brandHtml() { return `<img src="${brandIcon()}" alt=""><span class="brand-name">${esc(state.look.panel_name)}</span><span class="beta">Beta</span>`; }

// The line under every page.
function footerHtml() {
  const l = state.look;
  return `<footer class="foot">${l.footer_text ? `<div class="foot-own">${esc(l.footer_text)}</div>` : ""}
    <a href="${WEBSITE}" target="_blank" rel="noopener">${WEBSITE}</a><span>Rusty Panel Pro ${esc(l.version || "")}</span><span>© 2026 Ayoub Jardak</span></footer>`;
}

// ---------- the frame around every page ----------
async function shell(active, html) {
  const [servers, ext, sys] = await Promise.all([api("GET", "/servers").catch(() => []), api("GET", "/extensions/pages").catch(() => ({ pages: [] })), api("GET", "/system").catch(() => ({}))]);
  state.servers = servers; state.extPages = ext.pages; state.sys = sys;
  const link = (key, icon, label, href = "#/" + key, count = 0) => `<a href="${href}" class="${active === key ? "active" : ""}">${icon ? ico(icon) : ""}<span class="ellip">${esc(label)}</span>${count ? `<span class="count" title="Waiting for you">${count}</span>` : ""}</a>`;
  const serverLink = (s) => `<a href="#/server/${s.id}" class="${active === s.id ? "active" : ""}"><span class="dot ${s.status}"></span><span class="ellip">${esc(s.name)}</span></a>`;
  const own = isAdmin() ? servers.filter((s) => !s.owner || s.owner === state.me.id) : servers;
  const others = servers.length - own.length;
  $("#app").innerHTML = `
  <div class="layout">
    <aside class="sidebar" id="sidebar">
      <a class="brand" href="#/">${brandHtml()}</a>
      ${sys.may_create ? `<button class="btn-primary new-big" id="nav-create">${ico("plus")} New server</button>` : ""}
      <nav class="nav">
        ${link("dashboard", "home", "Servers")}
        ${isAdmin() ? link("users", "users", "Customers", "#/users", (sys.waiting || 0) + (sys.plan_requests || 0)) + link("extensions", "puzzle", "Games and extensions") + link("settings", "gear", "Admin settings") + link("audit", "list", "Activity") : link("plan", "card", "My plan")}
        ${link("account", "key", "My account")}
        ${state.extPages.map((x) => link("ext:" + x.id, "puzzle", x.name, "#/extension/" + esc(x.id))).join("")}
        ${own.length ? `<div class="nav-title">${others ? "Your servers" : "Jump to"}</div>${own.slice(0, 40).map(serverLink).join("")}` : ""}
      </nav>
      <div class="sidebar-foot" id="side-foot">${footHtml()}</div>
    </aside>
    <div class="shade" id="shade"></div>
    <div class="main">
      <header class="topbar">
        <button class="btn-icon menu-btn" id="menu-btn" aria-label="Menu">${ico("menu")}</button>
        <div class="crumb ellip" id="crumb"></div>
        <div class="user"><a href="#/account" class="who"><span class="avatar">${esc(state.me.username[0].toUpperCase())}</span><span class="who-name">${esc(state.me.username)}${isAdmin() ? `<small>Admin</small>` : ""}</span></a>
          <button class="btn-icon" id="logout" title="Sign out" aria-label="Sign out">${ico("exit")}</button></div>
      </header>
      ${state.look.announcement ? `<div class="announce">${esc(state.look.announcement)}</div>` : ""}
      <main class="content">${html}</main>
      ${footerHtml()}
    </div>
  </div>`;
  if ($("#nav-create")) $("#nav-create").onclick = () => newServer();
  const side = (open) => document.body.classList.toggle("side-open", open);
  side(false);
  $("#menu-btn").onclick = () => side(!document.body.classList.contains("side-open"));
  $("#shade").onclick = () => side(false);
  $$("#sidebar a").forEach((a) => a.addEventListener("click", () => side(false)));
  loadVersion().then(() => { if ($("#side-foot")) $("#side-foot").innerHTML = footHtml(); });
  $("#logout").onclick = async () => { await run(() => api("POST", "/logout")); state.me = null; location.hash = "#/login"; };
}
function footHtml() {
  const v = state.version;
  return `<a class="docs-link" href="https://rusty-panel.vercel.app/docs.html" target="_blank" rel="noopener">${ico("book")} Guides</a>
    ${v && v.update_available && isAdmin() ? `<a class="update-pill" href="#/settings/about">Update to ${esc(v.latest)}</a>` : ""}`;
}

// ---------- all servers ----------
const meter = (label, used, max, text) => `<div class="meter"><div class="meter-top"><span>${label}</span><b>${text}</b></div><div class="bar ${max && used / max > 0.9 ? "full" : ""}"><div style="width:${max ? Math.min(100, (used / max) * 100) : 0}%"></div></div></div>`;

// What's wrong with this computer, and how to fix it. Only admins get these facts.
function hostAlerts(sys) {
  const out = [];
  if (sys.docker_error) out.push(`<b>Docker isn't answering, so no server can start.</b> On the computer that runs the panel, type <span class="mono">sudo systemctl restart docker</span>. It said: ${esc(sys.docker_error)}`);
  else if (sys.docker && (!sys.docker.memory_limit || !sys.docker.cpu_limit)) {
    out.push(`<b>This Linux can't hold servers to their ${!sys.docker.memory_limit ? "memory" : "processor"} limit, so your customers' servers can't start.</b> ${!sys.docker.memory_limit
      ? `On a Raspberry Pi, add <span class="mono">cgroup_enable=memory cgroup_memory=1</span> to the end of the line in <span class="mono">/boot/firmware/cmdline.txt</span> and restart it.` : "Your Linux needs a kernel with processor limits (CFS quota)."} Your own servers do start.`);
  }
  const link = `<a href="#/settings/limits">Limits and renewals</a>`;
  if (sys.waiting) out.push(`<b>${sys.waiting === 1 ? "Somebody wants an account" : `${sys.waiting} people want an account`} on this panel.</b> Let them in, or say no, in <a href="#/users">Customers</a>.`);
  if (sys.plan_requests) out.push(`<b>${sys.plan_requests === 1 ? "A customer asks" : `${sys.plan_requests} customers ask`} for another plan.</b> Answer in <a href="#/users">Customers</a>.`);
  for (const s of (sys.busy || []).slice(0, 5)) out.push(`<b><a href="#/server/${esc(s.id)}">${esc(s.name)}</a>${s.owner ? " of " + esc(s.owner) : ""} has worked at full power for hours with nobody on it.</b> Some games and bots do that. It can also be somebody mining coins on your computer, so have a look.`);
  if (sys.no_disk_limit) out.push(`<b>Your customers have no disk limit yet, so one of them could fill this computer.</b> Pick one, or let the panel do it, in ${link}.`);
  if (sys.disk && !sys.disk.strict && sys.given.disk_mb) out.push(`<b>Disk limits aren't strict on this computer.</b> The panel measures every half minute and stops a server that's over its limit, so it can go over for a moment. It can't make closed disks here: ${esc(sys.disk.why_not || "unknown")}.`);
  if (sys.disk && sys.disk.free < 2147483648) out.push(`<b>This computer has only ${fmtBytes(sys.disk.free)} of disk free.</b> Delete old backups or other files, or servers stop saving.`);
  else if (sys.disk && sys.given.disk_mb * 1048576 > sys.disk.total) out.push(`Your servers may use ${gb(sys.given.disk_mb)} of disk together, and this computer has ${fmtBytes(sys.disk.total)}. That's fine until they really fill up.`);
  if (sys.given && sys.memory_total && sys.given.memory_mb * 1048576 > sys.memory_total) out.push(`Your servers may use ${gb(sys.given.memory_mb)} of memory together, and this computer has ${fmtBytes(sys.memory_total)}. That's fine while they don't all run at the same time.`);
  return out.map((t) => `<div class="note warn small">${t}</div>`).join("");
}

function serverCard(s) {
  const on = s.status === "running", mem = s.memory_mb * 1048576;
  const sub = [kindText(s), isAdmin() && s.owner_name ? s.owner_name : ""].filter(Boolean).map(esc).join(" &middot; ");
  const port = s.port ? `<span class="mono">${esc(location.hostname)}:${s.port}</span>` : "";
  return `<article class="s-card ${s.status}" data-id="${esc(s.id)}">
    <a class="s-main" href="#/server/${s.id}">${kindIcon(s)}<div class="s-text"><div class="s-name ellip">${esc(s.name)}</div><div class="s-sub ellip">${sub}</div></div><span class="pill ${s.status}">${STATUS[s.status] || esc(s.status)}</span></a>
    <div class="s-facts">
      ${s.edition === "bot" ? "" : `<div><span>Players</span><b>${on ? s.players.length : 0}${s.max_players ? " / " + s.max_players : ""}</b></div>`}
      <div><span>Processor</span><b>${on ? s.cpu.toFixed(0) + "%" : "-"}${s.cpu_limit ? ` <small>of ${s.cpu_limit}%</small>` : ""}</b></div>
      <div><span>Memory</span><b>${on ? fmtBytes(s.memory_used) : "-"} <small>of ${gb(s.memory_mb)}</small></b><div class="bar"><div style="width:${on ? Math.min(100, (s.memory_used / mem) * 100) : 0}%"></div></div></div>
      ${s.disk ? `<div><span>Disk</span><b>${fmtBytes(s.disk.used)} <small>of ${gb(s.disk_limit)}</small></b><div class="bar ${s.disk.used / s.disk.limit > 0.9 ? "full" : ""}"><div style="width:${Math.min(100, (s.disk.used / s.disk.limit) * 100)}%"></div></div></div>` : ""}
    </div>
    ${renewHtml(s)}${idleHtml(s)}
    <div class="s-foot"><div class="s-addr ellip">${port}</div><div class="row">${can("power") ? powerButtons(s, true) : ""}</div></div></article>`;
}

async function pageDashboard() {
  await shell("dashboard", `<div class="page-head"><div><h1>Servers</h1><div class="muted" id="d-sub"></div></div>
      <div class="row" id="d-tools"><div class="seg" id="d-seg"></div></div></div>
    <div id="d-alerts"></div><div class="meters" id="d-stats"></div><div class="s-grid" id="d-list"></div>`);
  $("#crumb").textContent = "Servers";
  let show = sessionStorage.getItem("show") || "all", last = "";
  const draw = async () => {
    const [sys, all] = await Promise.all([api("GET", "/system"), api("GET", "/servers")]);
    state.servers = all; state.sys = sys;
    all.forEach(syncNavDot);
    const kinds = [["all", "All", () => true], ["servers", "Servers", (s) => s.edition !== "bot"], ["bots", "Bots", (s) => s.edition === "bot"], ["mine", "Mine", (s) => !s.owner || s.owner === state.me.id]]
      .filter(([k]) => k === "all" || (k === "mine" ? isAdmin() && all.some((s) => s.owner && s.owner !== state.me.id) : all.some((s) => s.edition === "bot") && all.some((s) => s.edition !== "bot")));
    if (!kinds.some(([k]) => k === show)) show = "all";
    const list = all.filter(kinds.find(([k]) => k === show)[2]);
    const players = all.filter((s) => s.count_players && s.status === "running").reduce((n, s) => n + s.players.length, 0);
    $("#d-sub").textContent = all.length ? `${sys.running} of ${all.length} online${players ? `, ${players} ${players === 1 ? "player" : "players"}` : ""}` : "";
    $("#d-seg").innerHTML = kinds.length > 1 ? kinds.map(([k, l]) => `<button class="${k === show ? "on" : ""}" data-k="${k}">${l}</button>`).join("") : "";
    $$("#d-seg button").forEach((b) => (b.onclick = () => { show = b.dataset.k; sessionStorage.setItem("show", show); last = ""; draw(); }));
    $("#d-alerts").innerHTML = isAdmin() ? hostAlerts(sys) : "";
    $("#d-stats").innerHTML = isAdmin()
      ? meter("Processor", sys.cpu, 100, sys.cpu.toFixed(0) + "%") + meter("Memory", sys.memory_used, sys.memory_total, `${fmtBytes(sys.memory_used)} of ${fmtBytes(sys.memory_total)}`) + meter("Memory given to servers", sys.given.memory_mb * 1048576, sys.memory_total, gb(sys.given.memory_mb)) + (sys.disk ? meter("Disk", sys.disk.total - sys.disk.free, sys.disk.total, `${fmtBytes(sys.disk.free)} free`) : "")
      : sys.limits ? meter("Your servers", sys.limits.used.servers, sys.limits.max.servers, `${sys.limits.used.servers} of ${sys.limits.max.servers}`) + meter("Your memory", sys.limits.used.memory_mb, sys.limits.max.memory_mb, `${gb(sys.limits.used.memory_mb)} of ${gb(sys.limits.max.memory_mb)}`) + meter("Your processor", sys.limits.used.cpu, sys.limits.max.cpu, `${sys.limits.used.cpu / 100} of ${coresText(sys.limits.max.cpu)}`) + (sys.limits.max.disk_mb ? meter("Your disk", sys.limits.used.disk_mb, sys.limits.max.disk_mb, `${gb(sys.limits.used.disk_mb)} of ${gb(sys.limits.max.disk_mb)}`) : "") : "";
    const html = list.length ? list.map(serverCard).join("") : `<div class="welcome"><div class="welcome-ico">${cube("java")}${cube("proxy")}${cube("bedrock")}</div><h2>${all.length ? "Nothing here" : "No servers yet"}</h2>
      <p class="muted">${sys.may_create ? "Pick a game, give it a name, and it's ready to play in a few minutes." : "Ask an admin to give you a server."}</p>${sys.may_create ? `<button class="btn-primary btn-lg" id="d-new">${ico("plus")} Make your first server</button>` : ""}</div>`;
    // Only when something changed, so a button isn't swapped under the pointer.
    if (html === last) return;
    last = html;
    const box = $("#d-list");
    box.innerHTML = html;
    bindPower(box, draw); bindRenew(box, draw);
    if ($("#d-new")) $("#d-new").onclick = () => newServer();
  };
  await draw();
  every(3000, () => draw().catch(() => {}));
}

// ---------- making a server ----------
// How much this user can still give a new server. `now` is what this server has already.
async function room(now = { memory_mb: 0, cpu: 0, disk_mb: 0 }) {
  const sys = await api("GET", "/system"), l = sys.limits;
  if (!l) return { memory: Math.max(1024, Math.floor((sys.memory_total || 17179869184) / 1048576)), cpu: ((sys.docker && sys.docker.cpus) || 4) * 100, disk: Math.max(now.disk_mb, Math.floor(((sys.disk && sys.disk.free) || 107374182400) / 1048576)), limited: false, sys };
  // Without a disk limit there's nothing for a user to divide.
  return { memory: Math.max(0, l.max.memory_mb - l.used.memory_mb + now.memory_mb), cpu: Math.max(0, l.max.cpu - l.used.cpu + now.cpu), disk: l.max.disk_mb ? Math.max(0, l.max.disk_mb - l.used.disk_mb + now.disk_mb) : null, servers: l.max.servers - l.used.servers, limited: true, sys };
}
const roomFor = (s) => room({ memory_mb: s.memory_mb, cpu: s.cpu_limit, disk_mb: s.disk_limit });
const GAME_DISK = { "rust-game": 30720, palworld: 20480 };

// Memory, processor and disk, as sliders with a number next to them. Disk is in GB, 0 is no limit.
function powerFields(r, mem, cpu, least = 512, disk = 0) {
  const top = Math.max(least, r.memory), step = least < 512 ? 64 : MB_STEP;
  mem = Math.max(least, Math.min(mem, top));
  const c = r.limited ? Math.min(cpu || 100, r.cpu) || r.cpu : cpu;
  const inGb = (mb) => Math.floor((mb / 1024) * 100) / 100, dTop = inGb(r.disk || 0), dLeast = r.limited ? 0.2 : 0, d = inGb(r.limited ? Math.max(205, Math.min(disk || 10240, r.disk || 0)) : disk);
  return `<div class="slide" data-slide="mem"><div class="slide-top"><b>Memory</b><span class="slide-num"><input name="memory_mb" type="number" min="${least}" ${r.limited ? `max="${top}"` : ""} step="1" value="${mem}"> MB</span></div>
      <input type="range" min="${least}" max="${top}" step="${step}" value="${mem}" aria-label="Memory"><div class="muted small" data-say></div></div>
    <div class="slide" data-slide="cpu"><div class="slide-top"><b>Processor</b><span class="slide-num"><input name="cpu" type="number" min="${r.limited ? 10 : 0}" ${r.limited ? `max="${r.cpu}"` : ""} step="1" value="${c}"> %</span></div>
      <input type="range" min="${r.limited ? 10 : 0}" max="${r.cpu}" step="10" value="${c}" aria-label="Processor"><div class="muted small" data-say></div></div>
    ${r.disk === null ? "" : `<div class="slide" data-slide="disk"><div class="slide-top"><b>Disk</b><span class="slide-num"><input name="disk_gb" type="number" min="${dLeast}" ${r.limited ? `max="${Math.max(dLeast, dTop)}"` : ""} step="0.01" value="${d}" data-was="${d}" data-mb="${disk}"> GB</span></div>
      <input type="range" min="${dLeast}" max="${Math.max(dLeast, dTop)}" step="${dTop > 20 ? 1 : 0.1}" value="${d}" aria-label="Disk"><div class="muted small" data-say></div></div>`}
    <p class="muted small renews" data-renews></p>`;
}
// The disk field in MB. A number nobody touched stays exactly what it was.
const diskMb = (f) => (f.disk_gb ? (f.disk_gb.value === f.disk_gb.dataset.was && Number(f.disk_gb.dataset.mb) ? Number(f.disk_gb.dataset.mb) : Math.round(Number(f.disk_gb.value) * 1024)) : undefined);

// How often a server of this size has to be renewed. The same sum as in the panel's limits.rs.
function renewsEvery(sys, mem, cpu, disk) {
  const c = sys.computer, r = sys.renewals;
  if (!r.sizes || !c || !c.memory_mb) return { days: r.days };
  const part = (n, of) => Math.min(100, Math.floor((n * 100) / Math.max(1, of)));
  const p = [part(mem, c.memory_mb), cpu ? part(cpu, c.cpus * 100) : 100, part(disk || 10240, c.disk_mb)];
  const share = Math.floor(p.reduce((a, b) => a + b, 0) / p.length), i = share < 15 ? 0 : share < 30 ? 1 : 2;
  return { days: r.sizes[i], size: ["small", "middle-sized", "big"][i] };
}
const everyDays = (n) => (n === 1 ? "every day" : `every ${n} days`);

function bindSlides(root, r) {
  const renews = $("[data-renews]", root);
  const tellRenew = () => {
    if (!renews || !r.limited) return;
    const { days, size } = renewsEvery(r.sys, Number(root.memory_mb.value), Number(root.cpu.value), diskMb(root));
    renews.innerHTML = days ? `${ico("clock")} ${size ? `This is a ${size} server on this computer, so you renew it <b>${everyDays(days)}</b>.${size === "small" ? "" : " Smaller servers can wait longer."}` : `You renew it <b>${everyDays(days)}</b>.`}` : `${ico("clock")} It never has to be renewed.`;
  };
  $$("[data-slide]", root).forEach((d) => {
    const n = $("input[type=number]", d), s = $("input[type=range]", d), say = $("[data-say]", d), what = d.dataset.slide;
    const tell = () => {
      const v = Number(n.value) || 0, left = (t) => (r.limited ? ` You have ${t} left to give.` : "");
      say.textContent = what === "mem" ? `${gb(v)}.${r.limited ? left(gb(r.memory)) : ` This computer has ${gb(r.memory)}.`}`
        : what === "disk" ? (v ? `Its files and backups together.${r.limited ? left(gb(r.disk)) : ` This computer has ${gb(r.disk)} free.`}` : "No limit: it can fill the computer's disk.")
        : v ? `${coresText(v)}. 100% is one processor core.${left(coresText(r.cpu))}` : r.limited ? "You have no processor left to give. Make another server's smaller, or ask an admin." : "No limit: it can use every core.";
      s.style.setProperty("--at", `${((s.value - s.min) / Math.max(0.1, s.max - s.min)) * 100}%`);
      tellRenew();
    };
    s.oninput = () => { n.value = s.value; tell(); };
    n.oninput = () => { s.value = n.value; tell(); };
    tell();
  });
}

// Before an upload: does it fit? Says so at once, not after sending everything.
async function fitsDisk(s, files) {
  const now = await api("GET", "/servers/" + s.id).catch(() => s), size = [...files].reduce((n, f) => n + f.size, 0);
  if (!now.disk || size <= now.disk.room) return true;
  toast(`That's ${fmtBytes(size)}, and this server's disk has ${fmtBytes(now.disk.room)} left. Delete files or backups, or get a bigger disk limit.`, true);
  return false;
}

// A game's own settings.
function gameField(f, value, set = false) {
  const n = `name="g:${esc(f.name)}"`, label = `<b>${esc(f.label)}</b>${f.help ? ` &nbsp;${esc(f.help)}` : ""}`;
  if (f.kind === "switch") return `<label class="switch-row"><input type="checkbox" ${n} ${value === "true" ? "checked" : ""}><span class="switch"></span><span style="margin:0">${label}</span></label>`;
  if (f.kind === "choice") return `<label><span>${label}</span><select ${n}>${f.choices.map((c) => `<option ${c === value ? "selected" : ""}>${esc(c)}</option>`).join("")}</select></label>`;
  if (f.kind === "secret") return `<label><span>${label}</span><input type="password" autocomplete="new-password" ${n} placeholder="${set ? "Hidden. Type here to change it." : f.random ? "Leave empty for a random one" : "None"}"></label>`;
  return `<label><span>${label}</span><input ${n} ${f.kind === "number" ? `type="number" ${f.min != null ? `min="${f.min}"` : ""} ${f.max != null ? `max="${f.max}"` : ""}` : `maxlength="500"`} ${f.required ? "required" : ""} value="${esc(value)}"></label>`;
}
const gameFields = (game, value, set) => { const [on, rest] = [game.settings.filter((f) => f.kind === "switch"), game.settings.filter((f) => f.kind !== "switch")]; const draw = (f) => gameField(f, value(f), set); return [rest.map(draw).join(""), on.map(draw).join("")]; };
function gameValues(form, game) {
  const out = {};
  for (const f of game.settings) {
    const el = form.elements["g:" + f.name];
    if (!el || (f.kind === "secret" && !el.value)) continue;
    out[f.name] = f.kind === "switch" ? String(el.checked) : el.value;
  }
  return out;
}

async function newServer(pick) {
  const [fl, g, sys] = await Promise.all([api("GET", "/flavors"), api("GET", "/games"), api("GET", "/system")]);
  const shown = (l) => l.filter((x) => !fl.hidden.includes(x.id));
  const java = shown(fl.java), bedrock = shown(fl.bedrock).filter((x) => !fl.not_here.includes(x.id)), langs = fl.bots_enabled ? shown(fl.bot) : [];
  if (pick) return newDetails(pick, { fl, g, java, bedrock });
  const full = sys.limits && sys.limits.used.servers >= sys.limits.max.servers;
  const tile = (id, icon, name, text, off = "") => `<button type="button" class="tile" data-pick="${esc(id)}" ${off ? "disabled" : ""}>${icon}<b>${esc(name)}</b><span class="muted small">${esc(off || text)}</span></button>`;
  const hiddenHere = shown(fl.bedrock).length - bedrock.length;
  const m = modal(`<h2>What do you want to run?</h2>
    ${full ? `<div class="note warn small">You have ${sys.limits.used.servers} of ${sys.limits.max.servers} servers, so there's no room for one more. Delete one first, or ask an admin.</div>` : ""}
    <div class="tiles">
      ${java.length ? tile("java", cube("java"), "Minecraft Java", "Paper, Vanilla, Fabric, Forge and more") : ""}
      ${bedrock.length ? tile("bedrock", cube("bedrock"), "Minecraft Bedrock", fl.emulated.includes("bedrock") ? "For phones, consoles and Windows. Slower on ARM, like here." : "For phones, consoles and Windows") : hiddenHere ? tile("x", cube("bedrock"), "Minecraft Bedrock", "", "Mojang makes it for x64 computers only") : ""}
      ${g.games.map((x) => tile("game:" + x.id, `<img class="kind-ico" src="/api/games/${esc(x.id)}/icon" alt="" data-ph="${esc(x.name)}">`, x.name, x.description, x.runs_here ? "" : `It doesn't run on this kind of processor (${g.arch})`)).join("")}
      ${java.some((x) => x.id === "velocity") && java.some((x) => x.id === "paper") ? tile("network", cube("proxy"), "Minecraft network", "A proxy and two servers, connected for you") : ""}
      ${langs.length ? tile("bot", botIcon, "Bot", "A Discord bot or another program") : ""}
      ${isAdmin() ? `<button type="button" class="tile dashed" data-go="#/extensions">${ico("puzzle", "kind-ico")}<b>More games</b><span class="muted small">Get them from GitHub, or make your own</span></button>
      <button type="button" class="tile dashed" data-pick="import">${ico("down", "kind-ico")}<b>Bring your own</b><span class="muted small">A .zip of a Minecraft server you have</span></button>` : ""}
    </div><div class="modal-foot"><button data-close>Cancel</button></div>`, { wide: true });
  $$("[data-pick]", m).forEach((b) => { if (full) b.disabled = true; b.onclick = () => { const p = b.dataset.pick; if (p === "import") return importModal(); if (p === "network") return networkModal(); if (p === "bot") return createBotModal(langs, fl.bot_examples); newDetails(p, { fl, g, java, bedrock }); }; });
  $$("[data-go]", m).forEach((b) => (b.onclick = () => { closeModal(); location.hash = b.dataset.go; }));
}

const NO_EULA = ["pumpkin", "betteraltay", "pocketmine", "velocity", "waterdogpe"];

// Who it's for: only admins pick, and only when there's someone to pick.
async function ownerField(owner = "") {
  if (!isAdmin()) return "";
  const users = (await api("GET", "/users").catch(() => [])).filter((u) => u.id !== state.me.id);
  if (!users.length) return "";
  return `<label><span><b>Belongs to</b> &nbsp;- a customer's server counts in their limits and has to be renewed</span><select name="owner"><option value="">Admins</option>${users.map((u) => `<option value="${esc(u.id)}" ${u.id === owner ? "selected" : ""}>${esc(u.username)}</option>`).join("")}</select></label>`;
}

async function newDetails(kind, { fl, g, java, bedrock }) {
  const [r, st, owner] = await Promise.all([room(), isAdmin() ? api("GET", "/settings").catch(() => ({})) : {}, ownerField()]);
  const game = kind.startsWith("game:") ? g.games.find((x) => x.id === kind.slice(5)) : null;
  const flavors = kind === "java" ? java : bedrock;
  const first = game ? null : flavors.find((x) => x.id === (kind === "java" ? "paper" : "bedrock")) || flavors[0];
  const least = game ? game.memory.min_mb : 512, best = game ? game.memory.recommended_mb : st.default_memory_mb || 2048;
  const groups = game ? [] : [...new Set(flavors.map((x) => x.group))];
  const m = modal(`<div class="modal-title">${game ? `<img class="kind-ico" src="/api/games/${esc(game.id)}/icon" alt="" data-ph="${esc(game.name)}">` : cube(kind)}<h2>New ${esc(game ? game.name : EDITION[kind])} server</h2></div>
    ${r.limited && r.memory < least ? `<div class="note warn small">It needs ${gb(least)} of memory, and you have ${gb(r.memory)} left to give.</div>` : ""}
    ${r.limited && r.disk !== null && r.disk < 205 ? `<div class="note warn small">You have no disk left to give. Make another server's disk smaller, or ask an admin.</div>` : ""}
    <form id="ns">
      <label><span><b>Name</b></span><input name="name" required maxlength="60" placeholder="${game ? `My ${esc(game.name)} server` : "My survival world"}" autocomplete="off"></label>
      ${game ? (game.note ? `<div class="note small">${esc(game.note)}</div>` : "") : `<div class="form-grid">
        <label><span><b>Type</b></span><select name="flavor">${groups.map((x) => `<optgroup label="${esc(x)}">${flavors.filter((y) => y.group === x).map((y) => `<option value="${y.id}">${esc(y.label)}</option>`).join("")}</optgroup>`).join("")}</select></label>
        <label id="ns-ver"><span><b>Version</b></span><select name="version"><option value="latest">Latest</option></select></label></div>
      <div class="note small" id="ns-note"></div>
      <div class="note warn small" id="ns-slow" style="display:none"><b>This computer has an ARM processor, and Mojang makes this server for x64 only.</b> Box64 translates it while it runs, so it's slower, and Mojang doesn't support it. Give it 2 GB of memory or more and keep the world small. Paper with Geyser (under Minecraft Java) also lets Bedrock players in, and needs no translating.${fl.big_pages ? `<br>${esc(fl.big_pages)}` : ""}</div>`}
      ${powerFields(r, best, r.limited ? 100 : 0, least, game && GAME_DISK[game.id] && r.limited ? GAME_DISK[game.id] : 0)}
      ${game ? `<div class="form-grid">${gameFields(game, (f) => f.default, false)[0]}</div>${gameFields(game, (f) => f.default, false)[1]}` : ""}
      ${owner}
      <details class="more"><summary>More options</summary><div class="form-grid">
        <label><span><b>Port</b> &nbsp;- the number players connect to</span><input name="port" type="number" min="1024" max="65535" placeholder="Pick a free one for me"></label></div>
        ${r.limited ? `<p class="muted small">You can use ports ${r.sys.user_ports[0]} to ${r.sys.user_ports[1]}.</p>` : ""}</details>
      ${game ? "" : `<label class="check" id="ns-eula"><input type="checkbox" name="accept_eula"> <span>I accept the <a href="https://aka.ms/MinecraftEULA" target="_blank" rel="noopener">Minecraft End User License Agreement (EULA)</a></span></label>`}
      <div class="modal-foot"><button type="button" id="ns-back">Back</button><button class="btn-primary" id="ns-go">Make the server</button></div></form>`);
  const f = $("#ns", m);
  bindSlides(f, r);
  f.elements.name.focus();
  $("#ns-back", m).onclick = () => newServer();
  let load = 0;
  const type = async () => {
    const x = flavors.find((y) => y.id === f.flavor.value), my = ++load;
    $("#ns-note", m).textContent = x.note; $("#ns-note", m).style.display = x.note ? "" : "none";
    $("#ns-slow", m).style.display = fl.emulated.includes(x.id) ? "" : "none";
    const free = NO_EULA.includes(x.id);
    $("#ns-eula", m).style.display = free ? "none" : ""; f.accept_eula.required = !free;
    f.version.innerHTML = `<option value="latest">Latest</option>` + (x.id === "pumpkin" ? `<option value="nightly">Nightly build</option>` : "");
    const none = ["custom", "bedrock", "betteraltay", "pocketmine", "waterdogpe"].includes(x.id);
    $("#ns-ver", m).style.display = none ? "none" : "";
    if (none || x.id === "pumpkin") return;
    const v = await run(() => api("GET", "/versions/" + x.id));
    if (v && my === load) f.version.innerHTML = `<option value="latest">Latest</option>` + v.versions.slice(0, 120).map((y) => `<option>${esc(y)}</option>`).join("");
  };
  if (!game) { f.flavor.value = first.id; f.flavor.onchange = type; type(); }
  f.onsubmit = async (e) => {
    e.preventDefault();
    const body = { name: f.elements.name.value, edition: game ? "game" : kind, flavor: game ? game.id : f.flavor.value, version: game ? "" : f.version.value, memory_mb: Number(f.memory_mb.value), cpu: Number(f.cpu.value), disk_mb: diskMb(f) || undefined, accept_eula: !game && f.accept_eula.checked, owner: f.owner ? f.owner.value : "" };
    if (f.port.value) body.port = Number(f.port.value);
    if (game) body.values = gameValues(f, game);
    $("#ns-go", m).disabled = true;
    const s = await run(() => api("POST", "/servers", body));
    $("#ns-go", m).disabled = false;
    if (s) { closeModal(); location.hash = `#/server/${s.id}`; }
  };
}

// ---------- one customer ----------
function deleteUser(u) {
  const theirs = state.servers.filter((s) => s.owner === u.id);
  const m = modal(`<h2>Delete ${esc(u.username)}?</h2><p class="muted">They're signed out and can't sign in any more.</p><form id="du">
    ${theirs.length ? `<p><b>Their ${theirs.length === 1 ? "server" : theirs.length + " servers"}:</b> ${theirs.map((s) => esc(s.name)).join(", ")}</p>
      <label class="check"><input type="radio" name="w" value="keep" checked> <span>Keep ${theirs.length === 1 ? "it" : "them"}, for the admins</span></label>
      <label class="check"><input type="radio" name="w" value="delete"> <span>Delete ${theirs.length === 1 ? "it" : "them"} too, with all files and backups. This can't be undone.</span></label>` : ""}
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-red">Delete ${esc(u.username)}</button></div></form>`);
  $("#du", m).onsubmit = async (e) => {
    e.preventDefault();
    const all = !!e.target.w && e.target.w.value === "delete";
    $$("button", m).forEach((b) => (b.disabled = true));
    await run(() => api("DELETE", `/users/${u.id}?delete_servers=${all}`), "Account deleted");
    closeModal(); pageCustomers();
  };
}

let PERMS = [];
async function userModal(u, st, plans) {
  if (!PERMS.length) PERMS = (await api("GET", "/permissions")).permissions;
  const l = (u && u.limits) || {};
  const lim = (name, label, help, value, normal, step = 1) => `<label><span><b>${label}</b> &nbsp;${help}</span><input name="${name}" type="number" min="0" step="${step}" value="${value ?? ""}" data-normal="${normal}"></label>`;
  const shared = state.servers.filter((s) => !u || s.owner !== u.id);
  const m = modal(`<h2>${u ? "Edit " + esc(u.username) : "Add a customer"}</h2>${u && u.id !== state.me.id ? `<div class="row u-more">${u.role !== "admin" && u.admin.servers ? `<button class="btn-sm" id="u-renew">${ico("again")} Renew all their servers</button>` : ""}<button class="btn-sm btn-quiet" id="u-del">Delete this account</button></div>` : ""}<form id="uf">
    <div class="form-grid">${u ? "" : `<label><span><b>Username</b></span><input name="username" required autocomplete="off"></label>`}
    <label><span><b>${u ? "New password</b> &nbsp;- leave empty to keep it" : "Password</b> &nbsp;- 8 letters or more"}</span><input name="password" type="password" autocomplete="new-password" ${u ? "" : "required"} minlength="8"></label>
    <label><span><b>Email</b> &nbsp;- only admins and the user see it</span><input name="email" type="email" maxlength="254" autocomplete="off" value="${esc(u ? u.email : "")}" placeholder="Can stay empty"></label></div>
    <div class="choice"><label><input type="radio" name="role" value="user" ${!u || u.role === "user" ? "checked" : ""}><div><b>Customer</b><span class="muted small">Has their own servers, with limits</span></div></label>
      <label><input type="radio" name="role" value="admin" ${u && u.role === "admin" ? "checked" : ""}><div><b>Admin</b><span class="muted small">Can do everything, with no limits</span></div></label></div>
    <div id="u-user"><label><span><b>Plan</b></span><select name="plan"><option value="">No plan, the panel's normal limits</option>${plans.map((p) => `<option value="${esc(p.id)}" ${u ? (u.plan === p.id ? "selected" : "") : st.default_plan === p.id ? "selected" : ""}>${esc(p.name)}${p.price ? ", " + esc(p.price) : ""}: ${esc(planSize(p).slice(0, 2).join(", "))}</option>`).join("")}</select></label>
      <label><span><b>Note</b> &nbsp;- only admins see it</span><textarea name="note" rows="2" maxlength="1000" placeholder="Like an invoice number">${esc(u ? u.admin.note : "")}</textarea></label>
      <h3>Limits just for them</h3><p class="muted small" style="margin-top:-6px">Leave one empty to use the plan's number.</p><div class="form-grid">
      ${lim("max_servers", "Servers", "at most", l.max_servers, st.max_servers)}
      ${lim("max_memory_mb", "Memory", "in MB, for all their servers together", l.max_memory_mb, st.max_memory_mb)}
      ${lim("max_cpu", "Processor", "in %, for all together. 100 is one core.", l.max_cpu, st.max_cpu)}
      ${lim("max_disk_gb", "Disk", "in GB, for files and backups. 0 is no limit.", l.max_disk_mb == null ? null : l.max_disk_mb / 1024, "", 0.01)}
      ${lim("renew_days", "Renew every", "days. 0 is never.", l.renew_days, "")}</div>
      <details class="more" ${u && u.servers.length ? "open" : ""}><summary>Share other servers, and what they may do</summary>
      <div class="muted small">Other servers they can open. These don't count in their limits.</div>
      <div class="perm-grid">${shared.map((s) => `<label class="check"><input type="checkbox" name="srv" value="${s.id}" ${u && u.servers.includes(s.id) ? "checked" : ""}> <span>${esc(s.name)}</span></label>`).join("") || `<div class="muted small">There are none yet.</div>`}</div>
      <div class="muted small">What they may do on every server they can open, their own too</div>
      <div class="perm-grid">${PERMS.map((p) => `<label class="check"><input type="checkbox" name="perm" value="${p.id}" ${!u || u.permissions.includes(p.id) ? "checked" : ""}> <span>${esc(p.name)}</span></label>`).join("")}</div></details></div>
    ${u && u.two_factor ? `<label class="check"><input type="checkbox" name="reset2fa"> <span>Turn off their two-factor sign-in (if they lost their phone)</span></label>` : ""}
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">${u ? "Save" : "Add customer"}</button></div></form>`);
  const f = $("#uf", m);
  const toggle = () => ($("#u-user", m).style.display = f.role.value === "admin" ? "none" : "");
  $$("[name=role]", f).forEach((r) => (r.onchange = toggle)); toggle();
  // What an empty box means, for the plan that's picked now.
  const normal = () => {
    const p = plans.find((x) => x.id === f.plan.value), from = p ? "like the plan" : "like everyone", v = p || { servers: st.max_servers, memory_mb: st.max_memory_mb, cpu: st.max_cpu, disk_mb: st.max_disk_mb };
    const days = p && p.renew_days != null ? p.renew_days : st.renew_auto ? "By size" : st.renew_days;
    for (const [k, n] of [["max_servers", v.servers], ["max_memory_mb", v.memory_mb], ["max_cpu", v.cpu], ["max_disk_gb", v.disk_mb ? Math.round(v.disk_mb / 10.24) / 100 : "No limit"], ["renew_days", days]]) f[k].placeholder = `${n}, ${from}`;
  };
  f.plan.onchange = normal; normal();
  if ($("#u-del", m)) $("#u-del", m).onclick = () => deleteUser(u);
  if ($("#u-renew", m)) $("#u-renew", m).onclick = async (e) => { e.target.disabled = true; const r = await run(() => api("POST", `/users/${u.id}/renew`)); if (r) { toast(`Renewed ${plural(r.renewed, "server")}`); closeModal(); pageCustomers(); } };
  f.onsubmit = async (e) => {
    e.preventDefault();
    const n = (k) => (f[k].value === "" ? null : Number(f[k].value));
    const body = { role: f.role.value, plan: f.plan.value, note: f.note.value, email: f.email.value, servers: $$("input[name=srv]:checked", f).map((c) => c.value), permissions: $$("input[name=perm]:checked", f).map((c) => c.value),
      limits: { max_servers: n("max_servers"), max_memory_mb: n("max_memory_mb"), max_cpu: n("max_cpu"), max_disk_mb: n("max_disk_gb") === null ? null : Math.round(n("max_disk_gb") * 1024), renew_days: n("renew_days") } };
    if (f.reset2fa && f.reset2fa.checked) body.reset_2fa = true;
    if (f.password.value) body.password = f.password.value;
    const ok = u ? await run(() => api("PUT", "/users/" + u.id, body), "Saved") : await run(() => api("POST", "/users", { ...body, username: f.username.value }), "Customer added");
    if (ok) { closeModal(); pageCustomers(); }
  };
}

// ---------- admin settings ----------
const ACCENTS = [["#f0803c", "Rust"], ["#f2b33d", "Gold"], ["#4fb477", "Green"], ["#2bb5b8", "Teal"], ["#4f8df5", "Blue"], ["#8b6cf6", "Purple"], ["#e264a8", "Pink"], ["#e5534b", "Red"]];
const THEME_NAMES = { midnight: "Midnight", slate: "Slate", forest: "Forest", grape: "Grape", amoled: "Black", light: "Light", sand: "Sand", auto: "Like the device" };
const SETTINGS_TABS = [["hosting", "Hosting"], ["accounts", "New accounts"], ["bans", "Bans"], ["look", "Look"], ["limits", "Limits and renewals"], ["types", "Server types"], ["servers", "Servers"], ["links", "Connections"], ["https", "HTTPS"], ["about", "About"]];
const field = (name, label, help, value, attrs = "") => `<label><span><b>${esc(label)}</b>${help ? ` &nbsp;${esc(help)}` : ""}</span><input name="${name}" value="${esc(value)}" ${attrs}></label>`;
const switchRow = (name, on, label, help = "") => `<label class="switch-row"><input type="checkbox" name="${name}" ${on ? "checked" : ""}><span class="switch"></span><span class="switch-text"><b>${esc(label)}</b>${help ? `<span class="muted small">${esc(help)}</span>` : ""}</span></label>`;

async function pageSettings(tab = "hosting") {
  if (!isAdmin()) { location.hash = "#/"; return; }
  if (!SETTINGS_TABS.some(([k]) => k === tab)) tab = "hosting";
  const st = await api("GET", "/settings");
  await shell("settings", `<div class="page-head"><h1>Admin settings</h1></div>
    <div class="tabs">${SETTINGS_TABS.map(([k, l]) => `<a href="#/settings/${k}" class="${k === tab ? "active" : ""}">${l}</a>`).join("")}</div><div id="tab"></div>`);
  $("#crumb").textContent = "Admin settings";
  await { hosting: setHosting, bans: setBans, look: setLook, accounts: setAccounts, limits: setLimits, types: setTypes, servers: setServers, links: setLinks, https: setHttps, about: setAbout }[tab](st);
}
const saveSettings = (body, msg = "Saved") => run(() => api("PUT", "/settings", body), msg);

function setLook(st) {
  const custom = !ACCENTS.some(([c]) => c === st.accent);
  $("#tab").innerHTML = `<form id="look"><div class="grid-2">
    <div class="card"><h2>Name and icon</h2>
      <div class="icon-edit"><img src="${brandIcon()}" alt="" id="ic-now"><div><label class="btn" style="margin:0">Pick a picture<input type="file" id="ic-up" accept="image/png,image/jpeg,image/webp,image/gif" hidden></label>${st.icon ? ` <button type="button" class="btn-quiet" id="ic-rm">Use the normal one</button>` : ""}<p class="muted small" style="margin:8px 0 0">PNG, JPG, WebP or GIF. A square one looks best. It's in the menu, on the sign-in page and in the browser tab.</p></div></div>
      ${field("panel_name", "Panel name", "", st.panel_name, 'maxlength="40" required')}</div>
    <div class="card"><h2>Colours</h2>
      <div class="themes">${st.themes.map((t) => `<button type="button" class="theme ${t === st.theme ? "on" : ""}" data-t="${t}"><span class="theme-pic" data-theme="${t === "auto" ? "midnight" : t}">${t === "auto" ? `<i data-theme="light"></i>` : ""}<em></em><em></em><u></u></span>${THEME_NAMES[t] || esc(t)}</button>`).join("")}</div>
      <span class="muted small">Colour of buttons and links</span>
      <div class="row" id="swatches" style="margin:8px 0 16px">${ACCENTS.map(([c, n]) => `<button type="button" class="swatch ${c === st.accent ? "on" : ""}" data-c="${c}" title="${n}" aria-label="${n}" style="background:${c}"></button>`).join("")}
        <label class="swatch-custom"><input type="color" id="acc-own" value="${custom ? esc(st.accent) : "#f0803c"}"> Your own</label></div>
      <div class="muted small" style="margin-bottom:6px">Corners</div><div class="seg" id="corners">${[["round", "Round"], ["soft", "A little"], ["square", "Square"]].map(([k, l]) => `<button type="button" class="${k === st.corners ? "on" : ""}" data-k="${k}">${l}</button>`).join("")}</div></div></div>
    <div class="card"><h2>Texts</h2><div class="form-grid">
      ${field("announcement", "Announcement", "- a line at the top of every page. Empty shows none.", st.announcement, 'maxlength="500"')}
      ${field("login_message", "Sign-in message", "- shown on the sign-in page", st.login_message, 'maxlength="1000"')}
      ${field("footer_text", "Bottom text", "- shown above the website link", st.footer_text, 'maxlength="300"')}</div>
      <details class="more" ${st.custom_css ? "open" : ""}><summary>Your own CSS</summary><p class="muted small">Change anything about how the panel looks. If something goes wrong, open the panel's address with <span class="mono">#/settings/look</span> and empty this box, or type <span class="mono">sudo rusty-panel-pro reset-look</span> on the computer.</p>
      <textarea name="custom_css" class="mono" rows="8" spellcheck="false" placeholder=".s-card { border-width: 2px; }">${esc(st.custom_css)}</textarea></details></div>
    <div class="save-bar"><button class="btn-primary">Save the look</button><span class="muted small">Everyone who uses the panel sees it.</span></div></form>`;
  const f = $("#look"); let { accent, theme, corners } = st;
  const show = () => applyLook({ theme, accent, corners });
  const pickOne = (sel, b) => $$(sel).forEach((x) => x.classList.toggle("on", x === b));
  $$(".theme").forEach((b) => (b.onclick = () => { theme = b.dataset.t; pickOne(".theme", b); show(); }));
  $$(".swatch").forEach((b) => (b.onclick = () => { accent = b.dataset.c; pickOne(".swatch", b); show(); }));
  $("#acc-own").oninput = (e) => { accent = e.target.value; pickOne(".swatch", null); show(); };
  $$("#corners button").forEach((b) => (b.onclick = () => { corners = b.dataset.k; pickOne("#corners button", b); show(); }));
  $("#ic-up").onchange = async (e) => {
    const fd = new FormData(); fd.append("file", e.target.files[0]);
    if (await run(() => api("POST", "/branding/icon", fd), "New icon saved")) { await loadLook(); pageSettings("look"); }
  };
  if ($("#ic-rm")) $("#ic-rm").onclick = async () => { if (await run(() => api("DELETE", "/branding/icon"), "The normal icon is back")) { await loadLook(); pageSettings("look"); } };
  f.onsubmit = async (e) => {
    e.preventDefault();
    if (await saveSettings({ panel_name: f.panel_name.value, theme, accent, corners, announcement: f.announcement.value, login_message: f.login_message.value, footer_text: f.footer_text.value, custom_css: f.custom_css.value }, "Look saved")) { await loadLook(); pageSettings("look"); }
  };
}

async function setAccounts(st) {
  const { plans } = await api("GET", "/plans");
  const normal = { servers: st.max_servers, memory_mb: st.max_memory_mb, cpu: st.max_cpu, disk_mb: st.max_disk_mb };
  $("#tab").innerHTML = `<form id="acc"><div class="card"><h2>Creating accounts</h2>
      ${switchRow("register_on", st.register_on, "People can create an account", "Puts a Create an account button on the sign-in page. When it's off, only admins add customers.")}
      <div id="a-more">
        ${switchRow("auto_accept", !st.register_approve, "Auto accept new accounts", "They can use the panel at once. When it's off, they wait in Customers until an admin says yes.")}
        <label><span><b>New accounts start on</b></span><select name="default_plan"><option value="">No plan, the panel's normal limits</option>${plans.map((p) => `<option value="${esc(p.id)}" ${p.id === st.default_plan ? "selected" : ""}>${esc(p.name)}</option>`).join("")}</select></label>
        <label><span><b>Emails people can use</b></span><select name="mail"><option value="any">Any email address</option><option value="gmail" ${!st.email_domains.length && st.register_gmail_only ? "selected" : ""}>Gmail addresses only</option><option value="own" ${st.email_domains.length ? "selected" : ""}>Only these domains</option></select></label>
        <div id="a-mail">${field("email_domains", "Domains", "- like example.com, with a comma between two", st.email_domains.join(", "), 'maxlength="2000"')}</div>
        ${field("register_max", "Most accounts on this panel", "- no new accounts after that", st.register_max, 'type="number" min="1" max="10000" required')}
        <div class="note small" id="a-gets"></div>
        <div class="note warn small" id="a-open"></div>
        <p class="muted small">The panel doesn't send mail, so nobody checks that an email really belongs to the person who typed it. One address can have one account, and one place can make 3 accounts an hour.</p>
      </div></div>
    <div class="save-bar"><button class="btn-primary">Save</button></div></form>`;
  const f = $("#acc");
  const draw = () => {
    $("#a-more").style.display = f.register_on.checked ? "" : "none";
    const plan = plans.find((p) => p.id === f.default_plan.value), each = planSize(plan || normal), link = plan ? `<a href="#/settings/hosting">Hosting</a>` : `<a href="#/settings/limits">Limits and renewals</a>`;
    $("#a-gets").innerHTML = `Each new customer gets ${esc(each.slice(0, -1).join(", "))} and ${esc(each.at(-1))}. Change that in ${link}.`;
    $("#a-mail").style.display = f.mail.value === "own" ? "" : "none"; f.email_domains.required = f.mail.value === "own" && f.register_on.checked;
    const risks = [];
    if (f.auto_accept.checked) risks.push("<b>Anyone who can open this panel can run programs on this computer</b>, inside containers and your limits. Keep Auto accept off if your panel is open to the internet and you don't know who comes.");
    if (!(plan || normal).disk_mb) risks.push(`<b>There's no disk limit</b>, so one customer could fill this computer. Pick one in ${link}.`);
    $("#a-open").innerHTML = risks.join("<br>"); $("#a-open").style.display = risks.length ? "" : "none";
  };
  ["register_on", "auto_accept", "default_plan", "mail"].forEach((k) => (f[k].onchange = draw)); draw();
  f.onsubmit = async (e) => {
    e.preventDefault();
    const on = f.register_on.checked;
    if (await saveSettings({ register_on: on, register_approve: !f.auto_accept.checked, default_plan: f.default_plan.value, register_gmail_only: f.mail.value === "gmail", email_domains: f.mail.value === "own" ? f.email_domains.value.split(/[\s,;]+/).filter(Boolean) : [], register_max: Number(f.register_max.value) }, on ? "People can create an account now" : "Only admins add customers now")) pageSettings("accounts");
  };
}

async function setLimits(st) {
  let auto = await api("GET", "/limits/auto");
  const c = auto.computer, sizes = st.renew_sizes;
  const pick = (name, v, on, title, text) => `<label><input type="radio" name="${name}" value="${v}" ${on ? "checked" : ""}><div><b>${title}</b><span class="muted small">${text}</span></div></label>`;
  const days = 'type="number" min="0" max="3650" required';
  $("#tab").innerHTML = `<form id="lim"><div class="card"><h2>What each customer gets</h2><p class="muted small">These are the normal limits. They count for customers with no plan. Plans are in <a href="#/settings/hosting">Hosting</a>, and you can give one customer more or less in Customers. Admins have no limits.</p>
      ${switchRow("user_create", st.user_create, "Customers can make their own servers", "When it's off, only admins make servers and give them to customers.")}
      <div class="choice">${pick("la", "", !st.limits_auto, "I pick the numbers", "The same limits until you change them")}${pick("la", "1", st.limits_auto, "Auto", "The panel divides what this computer has")}</div>
      <div id="l-own"><div class="form-grid">${field("max_servers", "Servers", "at most", st.max_servers, 'type="number" min="0" max="10000"')}
        ${field("max_memory_mb", "Memory", "in MB, for all of a customer's servers together", st.max_memory_mb, 'type="number" min="0"')}
        ${field("max_cpu", "Processor", "in %, for all together. 100 is one core.", st.max_cpu, 'type="number" min="0"')}
        ${field("max_disk_gb", "Disk", "in GB, for files and backups together. 0 is no limit.", Math.round((st.max_disk_mb / 1024) * 100) / 100, 'type="number" min="0" step="0.01"')}</div></div>
      <div id="l-auto"><div class="form-grid">${field("auto_users", "Customers who share this computer", "", st.auto_users, 'type="number" min="1" max="1000"')}</div>
        <div class="kv" id="l-sum"></div>
        <p class="muted small">This computer has ${gb(c.memory_mb)} of memory, ${c.cpus} ${c.cpus === 1 ? "core" : "cores"} and ${gb(c.disk_room_mb)} of disk for servers. A part of each stays free for the system and other apps, like CasaOS. The numbers change only when the computer or the number of customers does.</p>
        <button type="button" class="btn-sm" id="l-take">Use these, but let me change them</button></div>
      ${auto.strict_disks ? `<p class="muted small">Linux itself holds the disk limit, for the game, uploads and backups. A full server can't write any more. Nothing is deleted.</p>` : `<div class="note warn small"><b>The disk limit isn't strict on this computer.</b> The panel measures every half minute and stops a server that's over its limit, so it can go over for a moment. Closed disks don't work here: ${esc(auto.why_not_strict || "unknown")}.</div>`}
      <div class="form-grid">${field("p0", "Ports from", "- the numbers customers' servers can use", st.user_ports[0], 'type="number" min="1024" max="65535"')}${field("p1", "Ports to", "", st.user_ports[1], 'type="number" min="1024" max="65535"')}</div></div>
    <div class="card"><h2>Renewing</h2><p class="muted small">A customer presses Renew to keep their server. This frees the memory of servers nobody uses any more. Admins' own servers never have to be renewed.</p>
      <div class="choice">${pick("ra", "", !st.renew_auto, "The same for every server", "You pick the number of days")}${pick("ra", "1", st.renew_auto, "Auto", "Big servers renew sooner, small ones later")}</div>
      <div id="r-own">${field("renew_days", "Renew every", "days. 0 turns renewing off.", st.renew_days, days)}</div>
      <div id="r-auto"><div class="form-grid">${field("rs0", "Small server", `days. Under ${auto.small_below}%.`, sizes[0], days)}${field("rs1", "Middle-sized server", `days. ${auto.small_below} to ${auto.middle_below - 1}%.`, sizes[1], days)}${field("rs2", "Big server", `days. ${auto.middle_below}% or more.`, sizes[2], days)}</div>
        <p class="muted small">The percentage is a server's part of this computer: the average of its memory, processor and disk. 0 days means that it never has to be renewed.</p></div>
      <p class="muted small">A change counts from each server's next renewal. Nobody loses time they already have.</p>
      <p style="margin:4px 0 8px"><b>When a server isn't renewed in time</b></p>
      <div class="choice">${pick("act", "keep", st.expired_action === "keep", "Stop it and keep its files", "It can be renewed and started again later")}${pick("act", "delete", st.expired_action === "delete", "Stop it, then delete it", "Its files and backups are gone for good")}</div>
      <div id="l-del"><div class="note warn small"><b>Deleted servers can't be brought back.</b> Customers see the day their server will be deleted. Servers that are stopped already get the full time from the moment you save.</div>
        ${field("delete_after_days", "Delete it after", "days without a renewal", st.delete_after_days, 'type="number" min="0" max="3650"')}</div></div>
    <div class="save-bar"><button class="btn-primary">Save</button></div></form>`;
  const f = $("#lim"), show = (id, on) => ($(id).style.display = on ? "" : "none"), n = (k) => Number(f[k].value) || 0;
  const sum = () => { const l = auto.limits; $("#l-sum").innerHTML = `<div><span>Servers</span>${l.servers}</div><div><span>Memory</span>${gb(l.memory_mb)}</div><div><span>Processor</span>${coresText(l.cpu)}</div><div><span>Disk</span>${gb(l.disk_mb)}</div>`; };
  const draw = () => { show("#l-own", !f.la.value); show("#l-auto", f.la.value); show("#r-own", !f.ra.value); show("#r-auto", f.ra.value); show("#l-del", f.act.value === "delete"); };
  $$("[type=radio]", f).forEach((r) => (r.onchange = draw)); draw(); sum();
  // Saved Auto numbers stay as they are, also when the disk filled up a bit since.
  if (st.limits_auto) { auto.limits = { servers: st.max_servers, memory_mb: st.max_memory_mb, cpu: st.max_cpu, disk_mb: st.max_disk_mb }; sum(); }
  f.auto_users.oninput = async () => { const v = n("auto_users"); if (v < 1) return; const a = await run(() => api("GET", "/limits/auto?users=" + v)); if (a && v === n("auto_users")) { auto = a; sum(); } };
  $("#l-take").onclick = () => { const l = auto.limits; f.max_servers.value = l.servers; f.max_memory_mb.value = l.memory_mb; f.max_cpu.value = l.cpu; f.max_disk_gb.value = l.disk_mb / 1024; f.la.value = ""; draw(); };
  f.onsubmit = async (e) => {
    e.preventDefault();
    if (f.act.value === "delete" && st.expired_action !== "delete" && !(await confirmBox("Delete servers that aren't renewed?", `A customer's server is stopped when its time is up. ${n("delete_after_days")} days later the panel deletes it with its files and backups, and nobody can bring it back.`, "Yes, delete them"))) return;
    const body = { user_create: f.user_create.checked, limits_auto: !!f.la.value, user_ports: [n("p0"), n("p1")], renew_auto: !!f.ra.value, expired_action: f.act.value, delete_after_days: n("delete_after_days") };
    Object.assign(body, f.la.value ? { auto_users: n("auto_users") } : { max_servers: n("max_servers"), max_memory_mb: n("max_memory_mb"), max_cpu: n("max_cpu"), max_disk_mb: Math.round(n("max_disk_gb") * 1024) });
    Object.assign(body, f.ra.value ? { renew_sizes: [n("rs0"), n("rs1"), n("rs2")] } : { renew_days: n("renew_days") });
    if (await saveSettings(body)) pageSettings("limits");
  };
}

async function setTypes() {
  const [fl, g] = await Promise.all([api("GET", "/flavors"), api("GET", "/games")]);
  let hidden = new Set(fl.hidden);
  const row = (x, icon) => `<label class="type-row">${icon}<div><b>${esc(x.label)}</b><span class="muted small">${esc(x.group || x.note || "")}</span></div><span class="switch-row"><input type="checkbox" data-type="${esc(x.id)}" ${hidden.has(x.id) ? "" : "checked"}><span class="switch"></span></span></label>`;
  $("#tab").innerHTML = `<div class="card"><h2>Bots</h2>${switchRow("bots", fl.bots_enabled, "Bots can be made on this panel", "Turn it off to take bots away. Bots that exist already keep working.")}
      <div class="types ${fl.bots_enabled ? "" : "off"}" id="t-bots">${fl.bot.map((x) => row(x, botIcon)).join("")}</div></div>
    <div class="card"><div class="card-head"><h2>Games</h2><a class="btn btn-sm" href="#/extensions">${ico("plus")} Add a game</a></div>
      ${g.games.length ? `<div class="types">${g.games.map((x) => `<div class="type-row"><img class="kind-ico" src="/api/games/${esc(x.id)}/icon" alt="" data-ph="${esc(x.name)}"><div><b>${esc(x.name)}</b><span class="muted small">Version ${esc(x.version)}${x.servers ? `, ${x.servers} ${x.servers === 1 ? "server" : "servers"}` : ""}</span></div><button class="btn-sm btn-quiet" data-grm="${esc(x.id)}" data-name="${esc(x.name)}">Delete</button></div>`).join("")}</div>` : `<p class="muted small">None yet. Rust and Palworld are ready to add.</p>`}</div>
    <div class="card"><h2>Minecraft Java</h2><div class="types">${fl.java.map((x) => row(x, cube(isProxy({ flavor: x.id }) ? "proxy" : x.id === "custom" ? "custom" : "java"))).join("")}</div></div>
    <div class="card"><h2>Minecraft Bedrock</h2><div class="types">${fl.bedrock.map((x) => row(x, cube(isProxy({ flavor: x.id }) ? "proxy" : "bedrock"))).join("")}</div></div>
    <p class="muted small">A type you switch off can't be picked for new servers. Servers that use it already keep working.</p>`;
  $("[name=bots]").onchange = async (e) => { const on = e.target.checked; if (await run(() => api("PUT", "/types", { bots_enabled: on }), on ? "Bots are on" : "Bots are off")) $("#t-bots").classList.toggle("off", !on); };
  $$("[data-type]").forEach((c) => (c.onchange = async () => {
    c.checked ? hidden.delete(c.dataset.type) : hidden.add(c.dataset.type);
    const r = await run(() => api("PUT", "/types", { hidden: [...hidden] }), "Saved");
    if (r) hidden = new Set(r.hidden); else c.checked = !c.checked;
  }));
  bindGameRemove(() => pageSettings("types"));
}

function setServers(st) {
  $("#tab").innerHTML = `<div class="card"><h2>New servers and backups</h2><form id="srv"><div class="form-grid">
      ${field("default_memory_mb", "Memory for a new server", "in MB", st.default_memory_mb, 'type="number" min="512" step="256"')}
      ${field("max_backups", "Backups to keep per server", "- 0 keeps all", st.max_backups, 'type="number" min="0" max="1000"')}</div>
      <button class="btn-primary">Save</button> <span class="muted small">When a new backup goes over the number, the oldest one is deleted.</span></form></div>
    <div class="card"><div class="card-head"><h2>Bedrock add-on catalog</h2><div class="row"><button class="btn-sm" id="c-add">Add an add-on</button><button class="btn-primary btn-sm" id="c-save">Save</button></div></div>
      <p class="muted small">Each one is a public GitHub repo. Installing it from a server's store downloads the .mcaddon or .mcpack from the repo's newest release.</p>
      <div class="table-wrap"><table><thead><tr><th>Name</th><th>Description</th><th>GitHub repo (owner/repo)</th><th></th></tr></thead><tbody id="cat">${st.bedrock_catalog.map(catRow).join("")}</tbody></table></div></div>`;
  $("#srv").onsubmit = (e) => { e.preventDefault(); const f = e.target; saveSettings({ default_memory_mb: Number(f.default_memory_mb.value), max_backups: Number(f.max_backups.value) }); };
  const bind = () => $$("[data-crm]").forEach((b) => (b.onclick = () => b.closest("tr").remove()));
  bind();
  $("#c-add").onclick = () => { $("#cat").insertAdjacentHTML("beforeend", catRow({ name: "", description: "", repo: "" })); bind(); };
  $("#c-save").onclick = () => saveSettings({ bedrock_catalog: $$("#cat tr").map((tr) => ({ name: $(".n", tr).value.trim(), description: $(".d", tr).value.trim(), repo: $(".r", tr).value.trim() })).filter((c) => c.name || c.repo) });
}
const catRow = (c) => `<tr><td><input class="n" value="${esc(c.name)}"></td><td><input class="d" value="${esc(c.description)}"></td><td><input class="r mono" value="${esc(c.repo)}" placeholder="owner/repo"></td><td class="actions"><button class="btn-sm" data-crm aria-label="Remove">&times;</button></td></tr>`;

function setLinks(st) {
  $("#tab").innerHTML = `<div class="card"><div class="card-head"><h2>Webhooks</h2><button class="btn-sm btn-primary" id="wh-new">${ico("plus")} Add webhook</button></div>
      <p class="muted small">Get a message in Discord, or any app that takes webhooks, when a server starts, stops, crashes, makes a backup or a player joins.</p><div id="wh-list"></div></div>
    <div class="card"><h2>CurseForge</h2><div class="note ${st.curseforge_key_set ? "" : "warn"} small">${st.curseforge_key_set ? (st.curseforge_key_from_env ? "Using your key from the CURSEFORGE_API_KEY setting." : "Using your own key. It's never shown again here.")
        : st.curseforge_proxy ? `No key, so the panel uses the free public proxy at ${esc(st.curseforge_proxy)}. Someone else runs it: it's slow at busy times, it can stop working, and CurseForge may refuse downloads without a key.` : "No key and no proxy, so CurseForge is off in the store."}</div>
      <p class="muted small">For full use, add your own free key: sign in at <a href="https://console.curseforge.com/" target="_blank" rel="noopener">console.curseforge.com</a>, open <b>API keys</b> and copy your key.</p>
      <form class="row" id="cf"><input name="key" type="password" autocomplete="off" placeholder="Paste your CurseForge API key" class="grow" style="width:auto"><button class="btn-primary">Save key</button>${st.curseforge_key_set && !st.curseforge_key_from_env ? `<button type="button" class="btn-red" id="cf-rm">Remove key</button>` : ""}</form>
      <form class="row" id="cfp" style="margin-top:12px"><label style="margin:0;flex:1"><span>Proxy used without a key (empty turns it off)</span><input name="proxy" value="${esc(st.curseforge_proxy)}" placeholder="${esc(st.curseforge_proxy_default)}"></label><button style="align-self:flex-end">Save proxy</button></form></div>`;
  drawWebhooks();
  $("#wh-new").onclick = () => webhookModal(null);
  $("#cf").onsubmit = async (e) => { e.preventDefault(); const key = e.target.key.value.trim(); if (!key) return toast("Paste the key first", true); if (await saveSettings({ curseforge_api_key: key }, "CurseForge key saved")) pageSettings("links"); };
  $("#cfp").onsubmit = async (e) => { e.preventDefault(); if (await saveSettings({ curseforge_proxy: e.target.proxy.value }, "Proxy saved")) pageSettings("links"); };
  if ($("#cf-rm")) $("#cf-rm").onclick = async () => { if ((await confirmBox("Remove the CurseForge key?", "Without a key, CurseForge goes back to the public proxy.", "Remove")) && (await saveSettings({ curseforge_api_key: "" }, "Key removed"))) pageSettings("links"); };
}

async function setHttps() {
  const h = await api("GET", "/https").catch(() => ({ enabled: false }));
  $("#tab").innerHTML = `<div class="card"><h2>HTTPS</h2>${h.enabled
    ? `<div class="note small">The panel uses HTTPS with ${h.kind === "self-signed" ? `a certificate it made itself, for ${esc((h.names || []).join(", "))}. Browsers warn about it the first time: choose <b>Advanced</b>, then <b>Continue</b>.` : "your own certificate."}</div>
      ${h.from_env ? `<p class="muted small">The certificate comes from the RPP_TLS_CERT and RPP_TLS_KEY settings.</p>` : `<p class="muted small">To use your own certificate, for example from Let's Encrypt, pick its PEM files. It's used straight away.</p>
      <form class="row" id="tls"><label style="margin:0"><span>Certificate (fullchain.pem)</span><input type="file" name="cert" accept=".pem,.crt,.cer"></label><label style="margin:0"><span>Private key (privkey.pem)</span><input type="file" name="key" accept=".pem,.key"></label>
        <button class="btn-primary" style="align-self:flex-end">Use my certificate</button>${h.kind !== "self-signed" ? `<button type="button" id="tls-reset" style="align-self:flex-end">Go back to the panel's own</button>` : ""}</form>`}`
    : `<div class="note warn small">HTTPS is off${h.wanted ? " because the certificate couldn't be loaded. The panel's log says why: <span class=\"mono\">sudo journalctl -u rusty-panel-pro</span>." : ". Passwords go over your network without a lock. To turn it on, take RPP_HTTPS=0 out of <span class=\"mono\">/etc/rusty-panel-pro.env</span> and restart the panel."}</div>`}</div>`;
  if ($("#tls")) $("#tls").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    if (!f.cert.files[0] || !f.key.files[0]) return toast("Pick both the certificate and the key", true);
    const fd = new FormData(); fd.append("cert", f.cert.files[0]); fd.append("key", f.key.files[0]);
    if (await run(() => api("POST", "/https", fd), "Certificate saved. Reload the page to use it.")) pageSettings("https");
  };
  if ($("#tls-reset")) $("#tls-reset").onclick = async () => {
    if ((await confirmBox("Go back to the panel's own certificate?", "Browsers will show a warning again the first time.", "Go back", false)) && (await run(() => api("POST", "/https/reset"), "Done"))) pageSettings("https");
  };
}

async function setAbout() {
  const sys = state.sys || {}, d = sys.docker || {};
  const draw = (v) => {
    $("#tab").innerHTML = (v ? aboutCard(v) : "") + `<div class="card"><h2>This computer</h2><div class="kv"><div><span>Processor</span>${esc(sys.arch)}, ${d.cpus || "?"} cores</div><div><span>Memory</span>${fmtBytes(sys.memory_total)}</div><div><span>Docker</span>${esc(d.version || "Not answering")}</div>
      <div><span>Disk</span>${sys.disk ? `${fmtBytes(sys.disk.free)} free of ${fmtBytes(sys.disk.total)}` : "-"}</div><div><span>Limits it can hold</span>${d.memory_limit && d.cpu_limit ? `Memory and processor${sys.disk && sys.disk.strict ? ", and disk" : ". Disk isn't strict"}` : d.version ? "Not all, see Servers" : "-"}</div></div></div>`;
    if ($("#check-update")) $("#check-update").onclick = async () => { $("#check-update").disabled = true; draw(await loadVersion(true)); if ($("#side-foot")) $("#side-foot").innerHTML = footHtml(); };
  };
  draw(await loadVersion());
}
function aboutCard(v) {
  const when = v.checked_at ? new Date(Number(v.checked_at) * 1000).toLocaleString() : "";
  const status = !v.checking ? `<span class="muted">Update checks are off (RPP_UPDATE_CHECK=off).</span>` : v.error ? `<span class="muted">Couldn't check for a newer version: ${esc(v.error)}.</span>` : v.update_available ? `<span class="tag">New</span> Version <b>${esc(v.latest)}</b> is out${v.latest_date ? `, from ${esc(v.latest_date)}` : ""}.` : "You have the newest version.";
  return `<div class="card" id="about"><div class="card-head"><h2>Rusty Panel Pro <span class="beta">Beta</span></h2><button class="btn-sm" id="check-update">Check for updates</button></div>
    <div class="about-grid"><div><span class="muted small">This version</span><div class="big mono">${esc(v.current)}</div></div><div><span class="muted small">Newest version</span><div class="big mono">${esc(v.latest || "?")}</div></div><div><span class="muted small">Last checked</span><div>${esc(when || "Not yet")}</div></div></div>
    <p style="margin:14px 0 6px">${status}</p>${v.notes ? `<p class="muted small" style="margin:0 0 10px">${esc(v.notes)}</p>` : ""}
    ${v.update_available ? `<div class="note small">To update, type this on the computer that runs the panel. Your servers keep running.<pre class="mono">sudo rusty-panel-pro update</pre></div>` : ""}
    <p class="muted small" style="margin:12px 0 0">This is a beta: things can still change or break, so keep backups. ${esc(v.copyright)}. Free and open source under the ${esc(v.license)} (GPLv3), with no warranty.${v.source ? ` <a href="${esc(v.source)}" target="_blank" rel="noopener">Source code on GitHub</a>.` : ""}</p></div>`;
}

// ---------- games and extensions ----------
function bindGameRemove(after) {
  $$("[data-grm]").forEach((b) => (b.onclick = async () => {
    if ((await confirmBox(`Delete ${b.dataset.name}?`, "It can't be picked for new servers any more. You can add it again later.", "Delete")) && (await run(() => api("DELETE", "/games/" + b.dataset.grm), "Deleted"))) after();
  }));
}

async function pageExtensions(tab) {
  if (!isAdmin()) { location.hash = "#/"; return; }
  clearPage();
  tab = tab || sessionStorage.getItem("extTab") || "games";
  sessionStorage.setItem("extTab", tab);
  const tabs = [["games", "Games"], ["panel", "Panel extensions"]];
  await shell("extensions", `<div class="page-head"><div><h1>Games and extensions</h1><div class="muted">${tab === "games" ? "Minecraft is built in. Every other game is an extension from GitHub." : "Small programs that add something to the panel itself."}</div></div>
      <div class="row"><label class="btn" style="margin:0">Add a .zip<input type="file" id="x-up" accept=".zip" hidden></label>${tab === "games" ? `<button id="g-new">Make a game</button>` : ""}</div></div>
    <div class="subtabs">${tabs.map(([k, l]) => `<button class="${k === tab ? "on" : ""}" data-x="${k}">${l}</button>`).join("")}</div>
    <div class="card"><h2>On this panel</h2><div id="x-list"></div></div>
    <div class="card"><div class="card-head"><h2>Get more from GitHub</h2><div class="row"><button class="btn-sm" id="st-again">Refresh</button><button class="btn-sm" id="st-repos">Other repos</button></div></div><div id="st-list"><div class="muted small">Looking on GitHub...</div></div></div>
    ${tab === "panel" ? `<div class="card"><div class="card-head"><h2>Make your own</h2><a class="btn btn-sm" href="/api/extensions/example" download>Download the example</a></div>
      <p class="muted small" style="margin:0">An extension is a .zip with some JavaScript in it. The example says hello to players and counts their visits. GUIDE.md inside explains everything an extension can use.</p></div>` : ""}`);
  $("#crumb").textContent = "Games and extensions";
  $$("[data-x]").forEach((b) => (b.onclick = () => pageExtensions(b.dataset.x)));
  $("#x-up").onchange = async (e) => {
    const file = e.target.files[0]; if (!file) return;
    const fd = new FormData(); fd.append("file", file, file.name); e.target.value = "";
    const r = await run(() => api("POST", tab === "games" ? "/games/upload" : "/extensions/review", fd));
    if (r && tab === "games") { toast(`${r.name} is ready to use`); pageExtensions("games"); } else if (r && r.game) { toast(`${r.game.name} is ready to use`); pageExtensions("games"); } else if (r) extReview(r);
  };
  if ($("#g-new")) $("#g-new").onclick = () => gameEditor();
  $("#st-again").onclick = () => drawStore(tab, true);
  $("#st-repos").onclick = () => storeRepos(tab);
  if (tab === "games") await drawGames(); else { await drawExtensions(); every(4000, () => { if (!$("#modal-root").innerHTML) drawExtensions().catch(() => {}); }); }
  drawStore(tab).catch((e) => { const b = $("#st-list"); if (b) b.innerHTML = `<div class="note warn small">${esc(e.message)}</div>`; });
}

const archText = (a) => (a.length === 1 ? (a[0] === "x64" ? "x64 computers only" : "ARM computers only") : "");
async function drawGames() {
  const { games, arch } = await api("GET", "/games"), box = $("#x-list");
  box.innerHTML = games.length ? `<div class="addon-list">${games.map((x) => `<div class="addon-row x-row"><img class="addon-icon smooth" src="/api/games/${esc(x.id)}/icon" alt="" data-ph="${esc(x.name)}"><div class="addon-main"><div class="addon-name">${esc(x.name)} <span class="muted small">${esc(x.version)}${x.author ? " by " + esc(x.author) : ""}</span>${x.runs_here ? "" : ` <span class="tag x-risky">Doesn't run here (${esc(arch)})</span>`}</div>
      <div class="addon-desc wrap">${esc(x.description)}</div><div class="muted small">${gb(x.memory.min_mb)} of memory or more${archText(x.arch) ? ", " + archText(x.arch) : ""}${x.servers ? `, ${x.servers} ${x.servers === 1 ? "server uses" : "servers use"} it` : ""}</div></div>
      <div class="row">${x.runs_here ? `<button class="btn-sm btn-primary" data-gnew="${esc(x.id)}">New server</button>` : ""}<button class="btn-sm" data-gedit="${esc(x.id)}">Change</button><a class="btn btn-sm" href="/api/games/${esc(x.id)}/export" download>Export</a><button class="btn-sm btn-quiet" data-grm="${esc(x.id)}" data-name="${esc(x.name)}">Delete</button></div></div>`).join("")}</div>`
    : `<div class="empty">No games yet. Add Rust or Palworld from the list below.</div>`;
  $$("[data-gnew]").forEach((b) => (b.onclick = () => newServer("game:" + b.dataset.gnew)));
  $$("[data-gedit]").forEach((b) => (b.onclick = async () => { const g = await run(() => api("GET", "/games/" + b.dataset.gedit)); if (g) gameEditor(g, b.dataset.gedit); }));
  bindGameRemove(() => pageExtensions("games"));
}

async function drawStore(tab, fresh = false) {
  const { sources } = await api("GET", "/store" + (fresh ? "?fresh=true" : "")), box = $("#st-list");
  if (!box) return;
  const kind = tab === "games" ? "game" : "panel";
  box.innerHTML = sources.map((s) => {
    const list = s.extensions.filter((x) => x.kind === kind);
    return `${sources.length > 1 ? `<h3 class="repo mono">${esc(s.repo)}${s.own ? "" : ` <span class="tag x-risky">Someone else's</span>`}</h3>` : ""}${s.error ? `<div class="note warn small">Couldn't read the list on GitHub: ${esc(s.error)}</div>` : ""}
      ${list.length ? `<div class="addon-list">${list.map((x) => `<div class="addon-row x-row">${phIcon(x.name, "addon-icon ph")}<div class="addon-main"><div class="addon-name">${esc(x.name)} <span class="muted small">${esc(x.version)}${x.author ? " by " + esc(x.author) : ""}</span></div><div class="addon-desc wrap">${esc(x.description)}</div>
        ${x.note ? `<div class="muted small">${esc(x.note)}</div>` : ""}<div class="muted small">${fmtBytes(x.size)}${archText(x.arch) ? ", " + archText(x.arch) : ""}</div></div>
        ${!x.runs_here ? `<span class="muted small">Not for this processor</span>` : x.installed && !x.update ? `<span class="tag">Added</span>` : `<button class="btn-primary" data-get="${esc(s.repo)}" data-id="${esc(x.id)}">${x.update ? `Update to ${esc(x.version)}` : `${ico("down")} Add`}</button>`}</div>`).join("")}</div>` : s.error ? "" : `<div class="empty">Nothing here yet.</div>`}`;
  }).join("");
  $$("[data-get]", box).forEach((b) => (b.onclick = async () => {
    b.disabled = true; b.textContent = "Downloading...";
    const own = sources.find((s) => s.repo === b.dataset.get).own;
    const go = own || kind === "panel" || (await confirmBox("Add a game from someone else?", `This game comes from ${b.dataset.get}, not from the maker of the panel. Its programs run in the game's own container and can't reach the panel or other servers, but only add what you trust.`, "Add it", false));
    const r = go && (await run(() => api("POST", "/store/install", { repo: b.dataset.get, id: b.dataset.id, kind })));
    if (r && r.game) { toast(`${r.game.name} is ready to use`); pageExtensions(tab); } else if (r) extReview(r); else drawStore(tab);
  }));
}

async function storeRepos(tab) {
  const st = await api("GET", "/settings");
  const m = modal(`<h2>Other GitHub repos</h2><p class="muted small">Other people can offer games and extensions in their own public repo. Write one per line, like <span class="mono">owner/repo</span>. Only add people you trust.</p>
    <form id="sr"><textarea name="r" rows="5" class="mono" placeholder="someone/their-games">${esc(st.stores.join("\n"))}</textarea><div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">Save</button></div></form>`);
  $("#sr", m).onsubmit = async (e) => { e.preventDefault(); if (await run(() => api("PUT", "/store/repos", { repos: e.target.r.value.split("\n") }), "Saved")) { closeModal(); drawStore(tab, true).catch((x) => toast(x.message, true)); } };
}

const GAME_START = {
  game: { id: "my-game", name: "My game", version: "1.0.0", author: "", description: "", image: "debian:trixie-slim", arch: ["x64", "arm64"], memory: { min_mb: 512, recommended_mb: 2048 },
    ports: [{ id: "game", name: "Game", protocol: "udp", port: 7777 }], settings: [{ name: "SERVER_NAME", label: "Server name", default: "My server" }], ready: "Server started", stop: "stop", console: { type: "typed" } },
  install: "#!/bin/sh\n# Runs once, and again when you press Update. The server's folder is /data.\nset -e\ncd /data\necho \"Put the download of the game here\"\n",
  start: "#!/bin/sh\n# Starts the server. The settings, PORT and MEMORY_MB are variables.\ncd /data\nexec ./server -port \"$PORT\" -name \"$SERVER_NAME\"\n",
};
function gameEditor(g = GAME_START, from = "") {
  const m = modal(`<h2>${from ? "Change " + esc(g.game.name) : "Make a game"}</h2>
    <p class="muted small">A game is three texts: what it is, how to get it, and how to start it. The guide is <a href="https://github.com/ayoubjardak-stack/rusty-panel-pro/blob/main/docs/GAMES.md" target="_blank" rel="noopener">docs/GAMES.md</a>. The scripts run inside the server's own container, never on the computer itself.</p>
    <form id="ge"><label><span><b>game.json</b> &nbsp;- its name, ports, memory, settings and console</span><textarea name="game" rows="14" class="mono" spellcheck="false">${esc(JSON.stringify(g.game, null, 2))}</textarea></label>
      <label><span><b>install.sh</b> &nbsp;- gets the game</span><textarea name="install" rows="7" class="mono" spellcheck="false">${esc(g.install)}</textarea></label>
      <label><span><b>start.sh</b> &nbsp;- starts it</span><textarea name="start" rows="7" class="mono" spellcheck="false">${esc(g.start)}</textarea></label>
      <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">Save the game</button></div></form>`, { wide: true });
  $("#ge", m).onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target; let game;
    try { game = JSON.parse(f.game.value); } catch (x) { return toast("game.json has a typing mistake: " + x.message, true); }
    if (await run(() => api("POST", "/games", { game, install: f.install.value, start: f.start.value, from }), "Game saved")) { closeModal(); pageExtensions("games"); }
  };
}

// ---------- a game server's settings ----------
async function tabGameConfig(s) {
  const [d, r, owner] = await Promise.all([s.game_missing ? null : api("GET", `/servers/${s.id}/game`), roomFor(s), ownerField(s.owner)]);
  const g = d && d.game;
  $("#tab").innerHTML = `${g ? `<div class="card"><h2>${esc(g.name)} settings</h2><form id="gs"><div class="form-grid">${gameFields(g, (f) => d.values[f.name], true)[0]}
        ${g.ports.slice(1).map((p) => field("p:" + p.id, `Port: ${p.name}`, p.protocol.toUpperCase(), d.ports[p.id], 'type="number" min="1024" max="65535"')).join("")}</div>${gameFields(g, (f) => d.values[f.name], true)[1]}
      <button class="btn-primary">Save</button> <span class="muted small">Changes apply at the next start.</span></form></div>` : `<div class="note warn small">The game "${esc(s.flavor)}" isn't on this panel any more, so this server can't start. An admin can add it again in Games and extensions.</div>`}
    ${commonConfig(s, r, owner, g ? `UDP and TCP, for ${g.name}` : "")}`;
  if (g) $("#gs").onsubmit = async (e) => {
    e.preventDefault();
    const ports = Object.fromEntries(g.ports.slice(1).map((p) => [p.id, Number(e.target.elements["p:" + p.id].value)]));
    if (await run(() => api("PUT", `/servers/${s.id}/game`, { values: gameValues(e.target, g), ports }), "Saved. Restart the server to use it.")) pageServer(s.id, "config");
  };
  bindCommon(s, r);
}

// The part of the settings that every kind of server has.
function commonConfig(s, r, owner, portHelp, extra = "") {
  const bot = s.edition === "bot", least = bot ? 64 : s.game ? s.game.memory.min_mb : 512;
  return `<div class="card"><h2>${bot ? "Bot" : "Server"} settings</h2><form id="cfg">
      <div class="form-grid">${field("name", "Name", "", s.name, 'maxlength="60" required')}${field("port", bot ? "Web page port" : "Port", bot ? "- only for a bot with a web page. It gets the number in the PORT variable." : portHelp, s.port || "", `type="number" min="1024" max="65535" ${bot ? 'placeholder="None"' : ""}`)}</div>
      ${powerFields(r, s.memory_mb, s.cpu_limit, least, s.disk_limit)}
      ${extra}${owner}
      <details class="more"><summary>More options</summary>
        ${field("more_ports", "More open ports", "- for plugins like a web map. Numbers with commas, 10 at most.", s.more_ports.join(", "), `class="mono" placeholder="8123"`)}
        ${s.edition === "game" ? "" : field("exec_command", "Start command", "- leave empty to use the panel's own, shown in grey", s.exec_command, `placeholder="${esc(s.default_command || "")}" class="mono"`)}
        ${field("stop_command", "Stop with", bot ? "- ^C sends Ctrl+C, which bots understand. Or a word that the bot reads." : "- typed in the console to stop it. ^C sends Ctrl+C.", s.stop_command, 'class="mono"')}
        <div class="form-grid">
          ${field("autostart_delay", "Wait before the auto start", "- in seconds", s.autostart_delay, 'type="number" min="0" max="3600"')}
          ${field("shutdown_timeout", "Time to stop", "- seconds before it's ended by force", s.shutdown_timeout, 'type="number" min="5" max="3600"')}
          ${field("ignored_exit_codes", "Exit codes that aren't a crash", "- with commas", s.ignored_exit_codes, 'class="mono"')}
          ${bot ? "" : field("log_days", "Delete old logs after", "- days. 0 keeps them.", s.log_days, 'type="number" min="0" max="3650"')}</div></details>
      ${switchRow("auto_start", s.auto_start, "Start it when the computer starts")}
      ${switchRow("crash_detection", s.crash_detection, "Start it again when it crashes")}
      ${bot ? "" : switchRow("count_players", s.count_players, "Count its players in the total")}
      ${switchRow("show_on_status", s.show_on_status, "Show it on the public status page")}
      <div class="row" style="margin-top:14px"><button class="btn-primary">Save</button><span class="muted small">Changes apply at the next start.</span></div></form></div>
    ${mine(s) ? `<div class="card danger"><h2>Delete this ${bot ? "bot" : "server"}</h2><p class="muted small">${isAdmin() ? "Its files are deleted. Backups are kept unless you tick the box." : "Its files and backups are deleted. This can't be undone."}</p>
      ${isAdmin() ? `<label class="check"><input type="checkbox" id="del-b"> <span>Also delete its backups</span></label>` : ""}<button class="btn-red" id="del">Delete ${esc(s.name)}</button></div>` : ""}`;
}
function bindCommon(s, r, more = () => ({})) {
  const f = $("#cfg"), num = (n) => Number(f[n].value) || 0;
  bindSlides(f, r);
  f.onsubmit = async (e) => {
    e.preventDefault();
    const body = { name: f.elements.name.value, port: num("port"), memory_mb: num("memory_mb"), cpu_limit: num("cpu"), disk_limit: diskMb(f), more_ports: f.more_ports.value.split(/[\s,]+/).filter(Boolean).map(Number), stop_command: f.stop_command.value, autostart_delay: num("autostart_delay"), shutdown_timeout: num("shutdown_timeout") || 60,
      ignored_exit_codes: f.ignored_exit_codes.value, auto_start: f.auto_start.checked, crash_detection: f.crash_detection.checked, show_on_status: f.show_on_status.checked, ...more(f, num) };
    if (body.more_ports.some((p) => !Number.isInteger(p) || p < 1 || p > 65535)) return toast("More open ports: write numbers with commas", true);
    if (f.log_days) body.log_days = num("log_days");
    if (f.count_players) body.count_players = f.count_players.checked;
    if (f.exec_command) body.exec_command = f.exec_command.value;
    if (f.owner) body.owner = f.owner.value;
    if (await run(() => api("PUT", "/servers/" + s.id, body), "Saved")) pageServer(s.id, "config");
  };
  if ($("#del")) $("#del").onclick = async () => {
    if (!(await confirmBox("Delete " + s.name + "?", "Everything in it is deleted. This can't be undone.", "Delete it"))) return;
    if (await run(() => api("DELETE", `/servers/${s.id}?delete_backups=${$("#del-b") ? $("#del-b").checked : true}`), "Deleted")) location.hash = "#/dashboard";
  };
}
