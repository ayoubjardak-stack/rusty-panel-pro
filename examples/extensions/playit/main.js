// playit.gg for Rusty Panel Pro. Each connected server gets playit.gg's own program in a container
// next to it. That container shares the server's network, so a tunnel's Local IP is always
// 127.0.0.1. It can reach what the server itself can reach, and gets none of the server's files.
//
// Not made by playit.gg. Players' tunnels, accounts and limits are theirs.

const API = "https://api.playit.gg";

/** What playit.gg says about one server's agent, kept for a few seconds so that a page can't flood it. */
const seen = new Map();

const PROBLEMS = {
  InvalidAgentKey: "playit.gg doesn't know this secret key. Copy it again, or make a new Docker agent there.",
  NoLongerValid: "This agent was deleted on playit.gg. Make a new Docker agent there and connect again.",
  AccountDoesNotExist: "The playit.gg account of this key is gone.",
  AccountNotAuthorized: "playit.gg has blocked this account.",
  EmailMustBeVerified: "Confirm your email address on playit.gg first.",
};

function ask(path, key) {
  const r = panel.fetch(API + path, { method: "POST", headers: { Authorization: `Agent-Key ${key}` }, body: {} });
  if (r.status === 429) throw new Error("playit.gg asks to slow down. Try again in a minute.");
  let v;
  try { v = r.json(); } catch { throw new Error(`playit.gg gave an answer that isn't right (${r.status}).`); }
  if (v.status === "success") return v.data;
  const why = v.data && (v.data.message ?? v.data);
  if (PROBLEMS[why]) throw Object.assign(new Error(PROBLEMS[why]), { sure: true });
  throw new Error(`playit.gg said no: ${typeof why === "string" ? why : JSON.stringify(why ?? r.status)}`);
}

/** The key, also out of the whole "docker run ..." or compose text that playit.gg shows. */
function keyFrom(text) {
  const keys = [...new Set(String(text ?? "").match(/\b[0-9a-f]{32,}\b/gi) || [])];
  if (keys.length > 1) throw new Error("There is more than one key in that text. Paste only the secret key.");
  if (!keys.length) throw new Error("That isn't a playit.gg secret key. It's a long row of digits and the letters a to f.");
  return keys[0].toLowerCase();
}

/** The type to pick on playit.gg for one of the server's ports. */
function typeFor(server, port) {
  if (port.name === "Java" && port.protocol === "tcp") return "Minecraft Java";
  if (port.name === "Bedrock") return "Minecraft Bedrock";
  if (server.type === "rust-game" && port === server.ports[0]) return "Rust";
  return { tcp: "TCP", udp: "UDP", both: "TCP+UDP" }[port.protocol];
}

const field = (t, name) => (t.agent_config?.fields || []).find((f) => f.name === name)?.value;

/** What's wrong with where a tunnel leads, or "". */
function problem(server, t) {
  if (t.disabled_reason) return `playit.gg has turned it off: ${t.disabled_reason}`;
  if (t.tunnel_type === "https") return "";
  const ip = field(t, "local_ip") ?? "127.0.0.1", port = Number(field(t, "local_port"));
  const ports = server.ports.map((p) => p.port).join(" or ");
  if (ip !== "127.0.0.1" && ip !== "localhost") return `Its Local IP is ${ip}. Change it to 127.0.0.1 on playit.gg.`;
  if (!port) return `It has no Local Port. Set it to ${ports} on playit.gg.`;
  const match = server.ports.find((p) => p.port === port);
  if (!match) return `Its Local Port is ${port}, but this server uses ${ports}. Change it on playit.gg.`;
  if (match.protocol !== "both" && t.port_type !== "both" && t.port_type !== match.protocol) {
    return `It's a ${String(t.port_type).toUpperCase()} tunnel, but port ${port} needs ${match.protocol.toUpperCase()}. Make a ${typeFor(server, match)} tunnel instead.`;
  }
  return "";
}

function tunnels(server, key) {
  const old = seen.get(server.id);
  if (old && old.key === key && Date.now() - old.at < 10_000) return old.data;
  let data;
  try {
    const r = ask("/v1/agents/rundata", key);
    data = {
      tunnels: (r.tunnels || []).map((t) => ({ name: t.name, address: t.display_address, type: t.tunnel_type_display, problem: problem(server, t) })),
      pending: (r.pending || []).map((t) => ({ name: t.name, text: t.status_msg })),
      notices: (r.notices || []).map((n) => n.message),
    };
  } catch (e) { data = { error: e.message }; }
  seen.set(server.id, { key, at: Date.now(), data });
  return data;
}

panel.page.on("servers", () => {
  const helpers = new Map(panel.helpers.list().map((h) => [h.server, h]));
  return panel.servers.list().filter((s) => helpers.has(s.id)).map((s) => {
    const h = helpers.get(s.id);
    return {
      id: s.id, name: s.name, running: s.status === "running", players: s.players.length,
      ports: s.ports.map((p) => ({ port: p.port, type: typeFor(s, p) })),
      on: h.on, status: h.status, error: h.error, connected: h.secrets.includes("SECRET_KEY"),
    };
  });
});

panel.page.on("tunnels", ({ id }) => {
  const key = panel.helpers.secrets(id).SECRET_KEY;
  return key ? tunnels(panel.servers.get(id), key) : { tunnels: [], pending: [], notices: [] };
});

panel.page.on("connect", ({ id, key }) => {
  const k = keyFrom(key);
  for (const h of panel.helpers.list()) {
    // One agent can only be in one place. With two, players end up on the wrong server.
    if (h.server !== id && h.secrets.length && panel.helpers.secrets(h.server).SECRET_KEY === k) {
      throw new Error(`${panel.servers.get(h.server).name} already uses this key. Each server needs an agent of its own on playit.gg.`);
    }
  }
  // Ask playit.gg first, so that a wrong key isn't saved. When it can't be reached, go on: its own
  // program keeps trying.
  try { ask("/v1/agents/rundata", k); } catch (e) { if (e.sure) throw e; panel.log(e.message); }
  panel.helpers.set(id, { on: true, secrets: { SECRET_KEY: k } });
  seen.delete(id);
});

panel.page.on("switch", ({ id, on }) => { panel.helpers.set(id, { on: !!on }); });
panel.page.on("disconnect", ({ id }) => { panel.helpers.remove(id); seen.delete(id); });
panel.page.on("log", ({ id }) => panel.helpers.log(id, 100));
