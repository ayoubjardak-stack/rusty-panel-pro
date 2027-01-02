// Rusty Panel Pro: what a hosting company works with. Customers, plans, bans, and a customer's own plan.
"use strict";

const plural = (n, w) => `${n} ${w}${n === 1 ? "" : "s"}`;
const team = () => state.look.company_name || "the people who run this panel";

// How customers reach the company: a link when it is one, otherwise the words themselves.
function contactHtml(text = state.look.support_contact) {
  const t = String(text || "").trim();
  if (!t) return "";
  if (/^https:\/\/[^\s"'<>]+$/i.test(t)) return `<a href="${esc(t)}" target="_blank" rel="noopener noreferrer">${esc(t.replace(/^https:\/\//i, "").replace(/\/$/, ""))}</a>`;
  if (/^[^\s@"'<>]+@[^\s@"'<>]+\.[^\s@"'<>]+$/.test(t)) return `<a href="mailto:${esc(t)}">${esc(t)}</a>`;
  return esc(t);
}
const helpLine = () => (contactHtml() ? `<p class="muted small auth-links">Need help? ${contactHtml()}</p>` : "");

// "3 minutes ago"
function agoText(t) {
  const s = Math.max(0, Date.now() / 1000 - t);
  if (s < 90) return "just now";
  if (s < 5400) return plural(Math.round(s / 60), "minute") + " ago";
  if (s < 129600) return plural(Math.round(s / 3600), "hour") + " ago";
  return plural(Math.round(s / 86400), "day") + " ago";
}

const planSize = (p) => [plural(p.servers, "server"), `${gb(p.memory_mb)} of memory`, p.cpu ? coresText(p.cpu) : "no processor limit", p.disk_mb ? `${gb(p.disk_mb)} of disk` : "no disk limit"];
const renewText = (days) => (days ? `Renewed ${everyDays(days)}` : "Never has to be renewed");

// ---------- a server's own timer for when nobody is on ----------
function idleForm(s) {
  const i = s.idle;
  if (!i || !i.can) return "";
  const on = i.after != null, most = i.most;
  return `<form class="idle-form" id="idle-f">${switchRow("on", on, "Stop when nobody is playing", most ? `${team() === state.look.company_name ? esc(team()) : "This panel"} stops it after ${plural(most, "minute")}. You can pick a shorter time.` : "It keeps its files. Press Start to play again.")}
    <div class="row" id="idle-n"><input name="minutes" type="number" min="5" max="${most || 10080}" value="${i.after || Math.min(10, most || 10)}" required aria-label="Minutes"><span>minutes with nobody on</span></div>
    <button class="btn-primary btn-sm">Save</button></form>`;
}
function bindIdle(s, after) {
  const f = $("#idle-f");
  if (!f) return;
  const most = s.idle.most, draw = () => { $("#idle-n").style.display = f.on.checked ? "" : "none"; f.minutes.disabled = !f.on.checked; };
  f.on.disabled = !!most; f.on.onchange = draw; draw();
  f.onsubmit = async (e) => {
    e.preventDefault();
    const n = f.on.checked ? Number(f.minutes.value) : 0;
    // The same as the panel's own time: then it follows that, also when it changes.
    const r = await run(() => api("PUT", `/servers/${s.id}/idle`, { minutes: n === (s.idle.given || 0) ? null : n }), n ? `It stops after ${plural(n, "minute")} with nobody on it` : "It stays on with nobody on it");
    if (r) { s.idle = r; after && after(); }
  };
}

// ---------- customers ----------
async function pageCustomers() {
  if (!isAdmin()) { location.hash = "#/"; return; }
  let [all, st, { plans }] = await Promise.all([api("GET", "/users"), api("GET", "/settings"), api("GET", "/plans")]);
  await shell("users", `<div class="page-head"><div><h1>Customers</h1><div class="muted" id="u-sub"></div></div><button class="btn-primary" id="u-new">${ico("plus")} Add a customer</button></div>
    <div id="u-wait"></div>
    <div class="u-tools"><div class="seg" id="u-seg"></div><input id="u-find" type="search" placeholder="Find a name or an email" aria-label="Find a customer"></div>
    <div class="card u-list" id="u-list"></div>
    <p class="muted small">Online means they have this panel open right now. Players in a game are on that server's own page.</p>`);
  $("#crumb").textContent = "Customers";
  let show = sessionStorage.getItem("customers") || "all", find = "", most = 100, last = "";
  // Drawn again after an answer: the page before this one stops.
  const own = $("#u-list");
  state.timers.forEach(clearInterval); state.timers = [];
  const planName = (id) => (plans.find((p) => p.id === id) || {}).name;
  const KINDS = [["all", "Everyone", () => true], ["online", "Online", (u) => u.admin.online], ["offline", "Offline", (u) => !u.admin.online], ["banned", "Banned", (u) => u.admin.ban]];

  const waitRow = (u, name, text, buttons) => `<div class="wait-row"><span class="avatar">${esc(u.username[0].toUpperCase())}</span><div class="wait-who"><b>${esc(name)}</b><span class="muted small">${text}</span></div><div class="row">${buttons}</div></div>`;
  const row = (u) => {
    const a = u.admin, ban = a.ban, admin = u.role === "admin";
    const seen = a.online ? `<b class="on-text">Online now</b>` : a.last_seen ? `<span title="${esc(fmtDate(a.last_seen))}">Seen ${esc(agoText(a.last_seen))}</span>` : "Not seen yet";
    const use = admin ? plural(a.servers, "server") : `${u.used.servers} of ${plural(u.max.servers, "server")}, ${gb(u.used.memory_mb)} of ${gb(u.max.memory_mb)}`;
    return `<div class="u-row ${ban ? "is-banned" : ""}"><span class="avatar ${a.online ? "here" : ""}">${esc(u.username[0].toUpperCase())}</span>
      <div class="u-who"><div class="ellip"><b>${esc(u.username)}</b>${u.id === state.me.id ? ` <span class="muted small">(you)</span>` : ""}</div>${u.email ? `<div class="muted small ellip" title="${esc(u.email)}">${esc(u.email)}</div>` : ""}</div>
      <div class="u-plan">${ban ? `<span class="tag bad">Banned${ban.until ? " until " + esc(new Date(ban.until * 1000).toLocaleDateString()) : ""}</span>` : admin ? `<span class="tag">Admin</span>` : planName(u.plan) ? `<span class="tag">${esc(planName(u.plan))}</span>` : `<span class="tag muted-tag">No plan</span>`}<div class="muted small">${esc(use)}</div></div>
      <div class="u-seen small">${seen}</div>
      <div class="row u-act"><button class="btn-sm" data-edit="${u.id}">Edit</button>${u.id === state.me.id ? "" : ban ? `<button class="btn-sm" data-unban="${u.id}">End ban</button>` : `<button class="btn-sm btn-quiet" data-ban="${u.id}">Ban</button>`}</div></div>`;
  };
  const by = (id) => all.find((u) => u.id === id);
  const again = async () => { all = await api("GET", "/users"); draw(); };

  const drawWaiting = () => {
    const wait = all.filter((u) => u.waiting), ask = all.filter((u) => !u.waiting && u.plan_request && planName(u.plan_request.plan));
    const wish = (u) => (u.plan_request && planName(u.plan_request.plan) ? `<b>Wants the ${esc(planName(u.plan_request.plan))} plan.</b> ` : "");
    return !wait.length && !ask.length ? "" : `<div class="card"><div class="card-head"><h2>Waiting for you</h2>${wait.length > 1 ? `<button class="btn-sm btn-quiet" id="w-none">Say no to all new accounts</button>` : ""}</div>
      ${wait.length ? `<p class="muted small">New accounts can't do anything until you let them in. Nobody checked that the email is really theirs.</p>` : ""}
      ${wait.map((u) => waitRow(u, u.username, `${wish(u)}${esc(u.email)} &middot; ${fmtDate(u.created)}`, `<button class="btn-sm btn-primary" data-yes="${u.id}">Let in</button><button class="btn-sm btn-quiet" data-no="${u.id}">Say no</button>`)).join("")}
      ${ask.map((u) => waitRow(u, u.username, `Asks for the <b>${esc(planName(u.plan_request.plan))}</b> plan, and has ${planName(u.plan) ? `<b>${esc(planName(u.plan))}</b>` : "no plan"} now &middot; ${fmtDate(u.plan_request.at)}`, `<button class="btn-sm btn-primary" data-give="${u.id}">Give it</button><button class="btn-sm btn-quiet" data-keep="${u.id}">Say no</button>`)).join("")}</div>`;
  };

  function draw() {
    if ($("#u-list") !== own) return;
    const users = all.filter((u) => !u.waiting), online = users.filter((u) => u.admin.online).length;
    const list = users.filter(KINDS.find(([k]) => k === show)[2]).filter((u) => !find || `${u.username} ${u.email} ${u.admin.note}`.toLowerCase().includes(find))
      .sort((a, b) => b.admin.online - a.admin.online || (a.admin.online ? 0 : b.admin.last_seen - a.admin.last_seen) || a.username.localeCompare(b.username));
    const waiting = drawWaiting();
    const html = list.slice(0, most).map(row).join("") + (list.length > most ? `<div class="empty"><button class="btn-sm" id="u-more">Show ${Math.min(100, list.length - most)} more</button></div>` : "") || `<div class="empty">${find ? "Nobody by that name here." : show === "online" ? "Nobody is here right now." : show === "banned" ? "Nobody is banned." : "Nobody yet."}</div>`;
    const key = waiting + html + show;
    if (key === last) return;
    last = key;
    $("#u-sub").textContent = `${online} of ${users.length} online now`;
    $("#u-seg").innerHTML = KINDS.map(([k, l, test]) => `<button class="${k === show ? "on" : ""}" data-k="${k}">${l} <span class="muted">${users.filter(test).length}</span></button>`).join("");
    $("#u-wait").innerHTML = waiting; $("#u-list").innerHTML = html;
    const on = (attr, fn) => $$(`[data-${attr}]`).forEach((b) => (b.onclick = () => fn(by(b.dataset[attr]), b)));
    $$("#u-seg button").forEach((b) => (b.onclick = () => { show = b.dataset.k; most = 100; sessionStorage.setItem("customers", show); draw(); }));
    if ($("#u-more")) $("#u-more").onclick = () => { most += 100; draw(); };
    on("edit", (u) => userModal(u, st, plans));
    on("ban", (u) => banModal(u, again));
    on("unban", async (u) => { if (await confirmBox(`End ${u.username}'s ban?`, "They can sign in again, and start their servers. The days of the ban don't count in their renewal time.", "End ban", false)) { await run(() => api("DELETE", `/users/${u.id}/ban`), "The ban is over"); again(); } });
    on("yes", async (u, b) => { b.disabled = true; await run(() => api("POST", `/users/${u.id}/approve`), "They can sign in now"); pageCustomers(); });
    on("no", async (u) => { if (await confirmBox(`Say no to ${u.username}?`, "Their account is deleted. They can ask again while people can create accounts.", "Say no")) { await run(() => api("DELETE", "/users/" + u.id), "Account deleted"); pageCustomers(); } });
    on("give", async (u, b) => { b.disabled = true; await run(() => api("POST", `/users/${u.id}/plan`, { yes: true, plan: u.plan_request.plan }), `${u.username} has the ${planName(u.plan_request.plan)} plan now`); pageCustomers(); });
    on("keep", async (u, b) => { b.disabled = true; await run(() => api("POST", `/users/${u.id}/plan`, { yes: false, plan: u.plan_request.plan }), "They keep the plan they have"); pageCustomers(); });
    if ($("#w-none")) $("#w-none").onclick = async () => {
      if (!(await confirmBox("Say no to all new accounts?", "Their accounts are deleted. Customers you let in before stay.", "Say no to all"))) return;
      await run(() => api("DELETE", "/users/waiting"), "Accounts deleted"); pageCustomers();
    };
  }
  draw();
  $("#u-new").onclick = () => userModal(null, st, plans);
  $("#u-find").oninput = (e) => { find = e.target.value.trim().toLowerCase(); most = 100; draw(); };
  every(10000, () => again().catch(() => {}));
}

function banModal(u, after) {
  const n = u.admin.servers;
  const m = modal(`<h2>Ban ${esc(u.username)}?</h2><p class="muted">They're signed out at once and can't sign in${n ? `, and ${n === 1 ? "their server stops" : `their ${n} servers stop`}. No files are deleted` : ""}. Their API keys stop working, and their email can't be used for a new account.</p><form id="bf">
    <label><span><b>Why?</b> &nbsp;They read this when they try to sign in</span><input name="reason" maxlength="300" placeholder="Can stay empty"></label>
    <div class="choice"><label><input type="radio" name="w" value="days" checked><div><b>For some days</b><span class="muted small">It ends by itself</span></div></label><label><input type="radio" name="w" value="good"><div><b>For good</b><span class="muted small">Until an admin ends it</span></div></label></div>
    <label id="b-days"><span><b>Days</b></span><input name="days" type="number" min="1" max="3650" value="7" required></label>
    <p class="muted small">Their renewal time stands still during the ban. When it ends, they get their account, servers and time back.</p>
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-red">Ban ${esc(u.username)}</button></div></form>`);
  const f = $("#bf", m), draw = () => { const d = f.w.value === "days"; $("#b-days").style.display = d ? "" : "none"; f.days.disabled = !d; };
  $$("[name=w]", f).forEach((r) => (r.onchange = draw));
  f.onsubmit = async (e) => {
    e.preventDefault();
    if (await run(() => api("POST", `/users/${u.id}/ban`, { reason: f.reason.value, days: f.w.value === "days" ? Number(f.days.value) : null }), `${u.username} is banned`)) { closeModal(); after(); }
  };
}

// ---------- a customer's own plan ----------
async function pagePlan() {
  if (isAdmin()) { location.hash = "#/settings/hosting"; return; }
  const r = await api("GET", "/me/plan"), p = r.plan, { used, max } = r;
  const asked = r.request && r.plans.find((x) => x.id === r.request.plan);
  const others = r.plans.filter((x) => !p || x.id !== p.id);
  const facts = [];
  if (r.renew_by_size) facts.push("Big servers are renewed sooner than small ones.");
  else facts.push(renewText(r.renew_days) + ".");
  if (r.renew_by_size || r.renew_days) {
    facts.push(r.self_renew ? "You press Renew on each server to keep it." : `${esc(team())} ${state.look.company_name ? "renews" : "renew"} it for you.`);
    if (r.next_renewal) facts.push(r.next_renewal * 1000 > Date.now() ? `The next one is on <b>${esc(fmtDate(r.next_renewal))}</b>.` : "<b>A server's time is up.</b>");
    facts.push(r.expired_action === "delete" ? `<b>A server that isn't renewed stops, and is deleted ${plural(r.delete_after_days, "day")} later.</b>` : "A server that isn't renewed stops, and keeps its files.");
  }
  if (r.idle_minutes) facts.push(`A server stops after ${plural(r.idle_minutes, "minute")} with nobody on it. Press Start when you want to play again.`);
  await shell("plan", `<div class="page-head"><h1>My plan</h1></div>
    <div class="card plan-now"><div class="card-head"><div><h2>${p ? esc(p.name) : "No plan"}</h2>${p && p.about ? `<div class="muted">${esc(p.about)}</div>` : p ? "" : `<div class="muted">You have this panel's normal limits.</div>`}</div>${p && p.price ? `<div class="price">${esc(p.price)}</div>` : ""}</div>
      <div class="meters">${meter("Servers", used.servers, max.servers, `${used.servers} of ${max.servers}`)}${meter("Memory", used.memory_mb, max.memory_mb, `${gb(used.memory_mb)} of ${gb(max.memory_mb)}`)}${meter("Processor", used.cpu, max.cpu, `${used.cpu / 100} of ${coresText(max.cpu)}`)}${max.disk_mb ? meter("Disk", used.disk_mb, max.disk_mb, `${gb(used.disk_mb)} of ${gb(max.disk_mb)}`) : ""}</div>
      <ul class="facts">${facts.map((t) => `<li>${t}</li>`).join("")}</ul></div>
    ${asked ? `<div class="note row"><span class="grow">You asked for the <b>${esc(asked.name)}</b> plan. An admin answers.</span><button class="btn-sm" id="p-back">Take it back</button></div>` : ""}
    ${others.length ? `<h2>${p ? "Other plans" : "Plans"}</h2><div class="plans">${others.map((x) => planCard(x, asked && asked.id === x.id ? `<div class="muted small">You asked for this one</div>` : x.fits ? `<button class="btn-primary" data-ask="${esc(x.id)}">Ask for this plan</button>` : `<div class="muted small">Too small for the servers you have now</div>`)).join("")}</div>
      <p class="muted small">You don't pay in this panel. ${esc(team())} ${state.look.company_name ? "sets" : "set"} your plan after you ask.</p>` : ""}
    ${contactHtml() ? `<p>Questions? ${contactHtml()}</p>` : ""}`);
  $("#crumb").textContent = "My plan";
  if ($("#p-back")) $("#p-back").onclick = async () => { await run(() => api("DELETE", "/me/plan"), "Taken back"); pagePlan(); };
  $$("[data-ask]").forEach((b) => (b.onclick = async () => { b.disabled = true; await run(() => api("POST", "/me/plan", { plan: b.dataset.ask }), "You asked for it. An admin answers."); pagePlan(); }));
}
const planCard = (p, foot, tags = "") => `<article class="card plan"><div><h3>${esc(p.name)}</h3>${p.price ? `<div class="price">${esc(p.price)}</div>` : ""}${tags}</div>${p.about ? `<p class="muted small">${esc(p.about)}</p>` : ""}
  <ul class="facts">${planSize(p).map((t) => `<li>${esc(t[0].toUpperCase() + t.slice(1))}</li>`).join("")}${p.renew_days != null ? `<li>${renewText(p.renew_days)}</li>` : ""}${p.idle_minutes ? `<li>Stops after ${plural(p.idle_minutes, "minute")} with nobody on</li>` : p.idle_minutes === 0 ? "<li>Stays on with nobody on it</li>" : ""}</ul><div class="plan-foot">${foot}</div></article>`;

// ---------- Admin settings: Hosting ----------
async function setHosting(st) {
  const { plans } = await api("GET", "/plans");
  $("#tab").innerHTML = `<div class="card"><div class="card-head"><div class="grow"><h2>Plans</h2><p class="muted small" style="margin:0">What you sell or give. A customer on a plan gets its limits. The panel takes no money: you get paid your own way, then give the plan in <a href="#/users">Customers</a>.</p></div><button class="btn-primary" id="p-new">${ico("plus")} Add a plan</button></div>
      ${plans.length ? `<div class="plans">${plans.map((p) => planCard(p, `<div class="muted small grow">${plural(p.customers, "customer")}${p.over ? `, <b>${p.over} over it</b>` : ""}</div><button class="btn-sm" data-pe="${esc(p.id)}">Edit</button><button class="btn-sm btn-quiet" data-pd="${esc(p.id)}">Delete</button>`, `${st.default_plan === p.id ? `<span class="tag">New accounts start here</span> ` : ""}${p.visible ? "" : `<span class="tag muted-tag">Hidden</span> `}${p.self_renew ? "" : `<span class="tag muted-tag">You renew it</span>`}`)).join("")}</div>`
        : `<div class="empty">No plans yet. Without one, each customer has the normal limits from <a href="#/settings/limits">Limits and renewals</a>.</div>`}</div>
    <form id="ho"><div class="grid-2"><div class="card"><h2>Your company</h2>
        ${field("company_name", "Company name", "- customers see it", st.company_name, 'maxlength="80" placeholder="Can stay empty"')}
        ${field("support_contact", "Support contact", "- an email, a link that starts with https://, or a phone number", st.support_contact, 'maxlength="200" placeholder="Can stay empty"')}
        <label><span><b>Message on the sign-in page</b></span><textarea name="login_message" rows="3" maxlength="1000" placeholder="Can stay empty">${esc(st.login_message)}</textarea></label></div>
      <div class="card"><h2>Servers nobody plays on</h2>
        ${switchRow("idle_on", st.idle_minutes > 0, "Stop a server when nobody is playing", "This frees its memory. Press Start to play again.")}
        <div id="h-idle">${field("idle_minutes", "Minutes with nobody on", "", st.idle_minutes || 10, 'type="number" min="5" max="10080" required')}
          ${switchRow("idle_admins", st.idle_minutes ? st.idle_admins : true, "Admins' own servers too", "When it's off, only customers' servers stop.")}</div>
        <p class="muted small">A server never stops while somebody plays, and keeps its files when it stops. One that can't say how many are on keeps running, and so do bots, proxies and the servers behind a proxy. A plan can have its own time, and so can each server, in its Schedule tab.</p>
        <h2 style="margin-top:22px">Safe accounts</h2>
        ${switchRow("require_2fa", st.require_2fa, "Everyone needs two-factor sign-in", "Who doesn't have it turns it on at their next visit. Turn on your own first, in My account.")}</div></div>
    <div class="save-bar"><button class="btn-primary">Save</button></div></form>`;
  const f = $("#ho"), draw = () => { $("#h-idle").style.display = f.idle_on.checked ? "" : "none"; f.idle_minutes.disabled = !f.idle_on.checked; };
  f.idle_on.onchange = draw; draw();
  f.onsubmit = async (e) => {
    e.preventDefault();
    const ok = await saveSettings({ company_name: f.company_name.value, support_contact: f.support_contact.value, login_message: f.login_message.value, idle_minutes: f.idle_on.checked ? Number(f.idle_minutes.value) : 0, ...(f.idle_on.checked ? { idle_admins: f.idle_admins.checked } : {}), require_2fa: f.require_2fa.checked });
    if (ok) { await loadLook(); pageSettings("hosting"); }
  };
  $("#p-new").onclick = () => planModal(null, st);
  $$("[data-pe]").forEach((b) => (b.onclick = () => planModal(plans.find((p) => p.id === b.dataset.pe), st)));
  $$("[data-pd]").forEach((b) => (b.onclick = async () => {
    const p = plans.find((x) => x.id === b.dataset.pd);
    if (await confirmBox(`Delete the ${p.name} plan?`, "You can't get it back. No customer is on it if this works.", "Delete")) { await run(() => api("DELETE", "/plans/" + p.id), "Plan deleted"); pageSettings("hosting"); }
  }));
}

function planModal(p, st) {
  const v = p || { name: "", about: "", price: "", servers: st.max_servers, memory_mb: st.max_memory_mb, cpu: st.max_cpu, disk_mb: st.max_disk_mb, renew_days: null, idle_minutes: null, self_renew: true, visible: true };
  const num = (k, label, help, value, attrs) => field(k, label, help, value ?? "", `type="number" ${attrs}`);
  const like = (n, unit) => (n ? `${n} ${unit}, like the panel` : "Never, like the panel");
  const m = modal(`<h2>${p ? "Edit " + esc(p.name) : "Add a plan"}</h2><form id="pf"><div class="form-grid">
      ${field("name", "Name", "", v.name, 'required maxlength="40" placeholder="Starter"')}${field("price", "Price", "- in your own words", v.price, 'maxlength="40" placeholder="5 EUR a month"')}</div>
    ${field("about", "Description", "", v.about, 'maxlength="300" placeholder="Can stay empty"')}
    <h3>What a customer gets</h3><div class="form-grid">
      ${num("servers", "Servers", "at most", v.servers, 'min="0" max="10000" required')}
      ${num("memory", "Memory", "in GB, for all their servers together", v.memory_mb / 1024, 'min="0" step="any" required')}
      ${num("cpu", "Processor", "in cores, for all together", v.cpu / 100, 'min="0" step="any" required')}
      ${num("disk", "Disk", "in GB. 0 is no limit.", v.disk_mb / 1024, 'min="0" step="any" required')}</div>
    <h3>Renewing and stopping</h3><div class="form-grid">
      ${num("renew_days", "Renew every", "days. 0 is never.", v.renew_days, `min="0" max="3650" placeholder="${st.renew_auto ? "By size, like the panel" : like(st.renew_days, "days")}"`)}
      ${num("idle_minutes", "Stop when nobody plays", "after this many minutes. 0 is never.", v.idle_minutes, `min="0" max="10080" placeholder="${like(st.idle_minutes, "minutes")}"`)}</div>
    ${switchRow("self_renew", v.self_renew, "Customers renew their servers themselves", "When it's off, only an admin renews, like after a payment.")}
    ${switchRow("visible", v.visible, "Customers can see this plan and ask for it", "An admin always answers.")}
    ${p && p.customers ? `<div class="note small">${plural(p.customers, "customer")} ${p.customers === 1 ? "has" : "have"} this plan and ${p.customers === 1 ? "gets" : "get"} the new numbers. Nothing stops or loses time. Who has more than a smaller plan allows keeps it, but can't add more.</div>` : ""}
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">${p ? "Save" : "Add plan"}</button></div></form>`);
  $("#pf", m).onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target, n = (k, by = 1) => Math.round(Number(f[k].value) * by), own = (k) => (f[k].value === "" ? null : n(k));
    const body = { name: f.name.value, price: f.price.value, about: f.about.value, servers: n("servers"), memory_mb: n("memory", 1024), cpu: n("cpu", 100), disk_mb: n("disk", 1024), renew_days: own("renew_days"), idle_minutes: own("idle_minutes"), self_renew: f.self_renew.checked, visible: f.visible.checked };
    if (await run(() => (p ? api("PUT", "/plans/" + p.id, body) : api("POST", "/plans", body)), p ? "Saved" : "Plan added")) { closeModal(); pageSettings("hosting"); }
  };
}

// ---------- Admin settings: Bans ----------
async function setBans(st) {
  const [b, users] = await Promise.all([api("GET", "/bans"), api("GET", "/users")]);
  const banned = users.filter((u) => u.admin.ban);
  const until = (t) => (t ? "until " + esc(fmtDate(t)) : "for good");
  const row = (name, text, button) => `<div class="wait-row"><div class="wait-who"><b>${esc(name)}</b><span class="muted small">${text}</span></div>${button}</div>`;
  $("#tab").innerHTML = `<form id="ba"><div class="card"><h2>Auto ban</h2>
      ${switchRow("auto_ban", st.auto_ban, "Auto ban", "Blocks an internet address for a while when somebody there types too many wrong passwords, or keeps making new accounts.")}
      <div id="b-more"><div class="form-grid">${field("auto_ban_tries", "Wrong passwords in 10 minutes", "", st.auto_ban_tries, 'type="number" min="3" max="1000" required')}${field("auto_ban_minutes", "Block the address for", "minutes", st.auto_ban_minutes, 'type="number" min="1" max="43200" required')}</div>
        <p class="muted small">It blocks the address, never the account, so nobody can lock a customer or you out with wrong passwords. Who is signed in there stays signed in. An address that an admin or three customers used in the last day isn't blocked, because it's an office or a home. People are only banned by you.</p></div>
      <h2 style="margin-top:22px">Servers that work too hard</h2>
      ${switchRow("busy_on", st.busy_hours > 0, "Warn me about servers at full power", "Tells the admins when a customer's server uses all its processor for hours with nobody on it, like when somebody mines coins.")}
      <div id="b-busy">${field("busy_hours", "Warn after", "hours", st.busy_hours || 6, 'type="number" min="1" max="720" required')}<p class="muted small">It's only a warning. Some games and bots really need that much, so you look and decide.</p></div></div>
    <div class="save-bar" style="margin-bottom:20px"><button class="btn-primary">Save</button></div></form>
    <div class="card"><h2>Banned customers</h2>${banned.map((u) => row(u.username, `${until(u.admin.ban.until)}, by ${esc(u.admin.ban.by)}${u.admin.ban.reason ? `: ${esc(u.admin.ban.reason)}` : ""}`, `<button class="btn-sm" data-u="${u.id}">End ban</button>`)).join("") || `<div class="muted small">Nobody. Ban somebody in <a href="#/users">Customers</a>.</div>`}</div>
    <div class="card"><h2>Blocked addresses</h2>${b.addresses.map((x) => row(x.address, `${esc(x.why)}. Blocked ${until(x.until)}`, `<button class="btn-sm" data-a="${esc(x.address)}">Unblock</button>`)).join("") || `<div class="muted small">None right now.</div>`}</div>
    ${b.emails.length ? `<div class="card"><h2>Banned emails</h2><p class="muted small">Their banned accounts were deleted. These emails can't make a new one.</p>${b.emails.map((x) => row(x.email, `${until(x.until)}${x.reason ? `: ${esc(x.reason)}` : ""}`, `<button class="btn-sm" data-m="${esc(x.email)}">Allow again</button>`)).join("")}</div>` : ""}`;
  const f = $("#ba"), draw = () => { for (const [k, id, names] of [["auto_ban", "#b-more", ["auto_ban_tries", "auto_ban_minutes"]], ["busy_on", "#b-busy", ["busy_hours"]]]) { const on = f[k].checked; $(id).style.display = on ? "" : "none"; names.forEach((n) => (f[n].disabled = !on)); } };
  f.auto_ban.onchange = f.busy_on.onchange = draw; draw();
  f.onsubmit = async (e) => {
    e.preventDefault();
    const body = { auto_ban: f.auto_ban.checked, busy_hours: f.busy_on.checked ? Number(f.busy_hours.value) : 0 };
    if (body.auto_ban) Object.assign(body, { auto_ban_tries: Number(f.auto_ban_tries.value), auto_ban_minutes: Number(f.auto_ban_minutes.value) });
    if (await saveSettings(body)) pageSettings("bans");
  };
  const lift = (attr, call, msg) => $$(`[data-${attr}]`).forEach((x) => (x.onclick = async () => { x.disabled = true; await run(() => call(x.dataset[attr]), msg); pageSettings("bans"); }));
  lift("u", (id) => api("DELETE", `/users/${id}/ban`), "The ban is over");
  lift("a", (address) => api("POST", "/bans/remove", { address }), "Unblocked");
  lift("m", (email) => api("POST", "/bans/remove", { email }), "That email can be used again");
}

// ---------- two-factor sign-in that the company asks for ----------
async function need2fa() {
  clearPage();
  const r = await run(() => api("POST", "/me/2fa/start"));
  if (!r) return;
  $("#app").innerHTML = `<div class="center-page"><div class="card auth-card"><div class="brand">${brandHtml()}</div><h2>One more step</h2>
    <p class="muted">This panel asks everyone for two-factor sign-in. Scan this with an app like Google Authenticator, or type the key by hand.</p>
    <div class="qr">${r.qr}</div><p class="mono small" style="word-break:break-all;text-align:center">${esc(r.secret)}</p>
    <form id="n2"><label><span>The 6-digit code the app shows</span><input name="code" inputmode="numeric" autocomplete="one-time-code" placeholder="123456" required></label><button class="btn-primary auth-wide">Turn on</button></form>
    <p class="muted small auth-links"><a href="#/login" id="n-out">Sign out</a></p>${helpLine()}</div>${footerHtml()}</div>`;
  $("#n-out").onclick = async (e) => { e.preventDefault(); await run(() => api("POST", "/logout")); state.me = null; location.hash = "#/login"; router(); };
  $("#n2").onsubmit = async (e) => {
    e.preventDefault();
    const ok = await run(() => api("POST", "/me/2fa/confirm", { code: e.target.code.value }));
    if (!ok) return;
    const card = $(".auth-card");
    card.innerHTML = `<div class="brand">${brandHtml()}</div><h2>Two-factor sign-in is on</h2><p class="muted small">Keep these recovery codes somewhere safe. Each one signs you in once if you lose your phone. They aren't shown again.</p>
      <pre class="mono recovery">${ok.recovery_codes.map(esc).join("\n")}</pre><button class="btn-primary auth-wide" id="n-go">I saved them</button>`;
    $("#n-go").onclick = () => { state.me = null; router(); };
  };
}

// Keeps "online" true while the panel is open, and notices a ban or a new rule.
setInterval(async () => {
  if (!state.me || ["#/login", "#/register", "#/setup"].includes(location.hash)) return;
  try {
    const was = state.me.must_2fa;
    state.me = await api("GET", "/me");
    if (state.me.must_2fa && !was) router();
  } catch {}
}, 45000);
