//! Which ports servers use, and which are free.

use crate::docker::Port;
use crate::error::{ApiResult, AppError};
use crate::store::{Edition, ServerConfig};
use crate::AppState;

/// Does this server listen on its main port and the one after it?
fn pair(cfg: &ServerConfig) -> bool {
    crate::flavors::bedrock_ports(cfg.edition, &cfg.flavor)
}

/// Every port that belongs to a server.
pub fn of(cfg: &ServerConfig) -> Vec<u16> {
    let mut v = vec![cfg.port, cfg.bedrock_port];
    if pair(cfg) {
        v.push(cfg.port.saturating_add(1));
    }
    v.extend(&cfg.more_ports);
    v.extend(cfg.ports.values());
    v.retain(|p| *p > 0);
    v.sort_unstable();
    v.dedup();
    v
}

/// The ports that people connect to, with what each is for.
pub fn for_players(cfg: &ServerConfig) -> Vec<serde_json::Value> {
    let mut out: Vec<(String, &str, u16)> = match cfg.edition {
        Edition::Bot => vec![],
        Edition::Game => crate::games::named_ports(cfg),
        _ if pair(cfg) => vec![("Bedrock".into(), "udp", cfg.port)],
        _ => vec![("Java".into(), "tcp", cfg.port)],
    };
    if cfg.bedrock_port > 0 && cfg.edition != Edition::Game {
        out.push(("Bedrock".into(), "udp", cfg.bedrock_port));
    }
    out.extend(cfg.more_ports.iter().map(|p| ("Extra".into(), "both", *p)));
    out.into_iter().map(|(name, protocol, port)| serde_json::json!({ "name": name, "protocol": protocol, "port": port })).collect()
}

/// The ports to open for its container.
pub fn container_ports(st: &AppState, cfg: &ServerConfig) -> Vec<Port> {
    if cfg.edition == Edition::Game {
        let mut v = crate::games::open_ports(st, cfg);
        for p in &cfg.more_ports {
            v.extend([false, true].map(|udp| Port { host: *p, inside: *p, udp }));
        }
        return v;
    }
    of(cfg).into_iter().flat_map(|p| [false, true].map(|udp| Port { host: p, inside: p, udp })).collect()
}

/// Ports of the other Docker apps on this computer, like CasaOS apps, Crafty or Rusty Panel. An app
/// that's off keeps its ports, or it couldn't start again.
static OTHER_APPS: std::sync::LazyLock<std::sync::RwLock<std::collections::HashSet<u16>>> = std::sync::LazyLock::new(Default::default);

/// Look which ports the other Docker apps have, now and then every half minute.
pub async fn watch_other_apps() {
    loop {
        if let Ok(p) = crate::docker::ports_of_others().await {
            *OTHER_APPS.write().unwrap() = p;
        }
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
    }
}

fn other_app(port: u16) -> bool {
    OTHER_APPS.read().unwrap().contains(&port)
}

/// Can this computer still give this port away? Other programs, like another panel, may have it.
pub fn open_here(port: u16) -> bool {
    if other_app(port) {
        return false;
    }
    let any = std::net::Ipv4Addr::UNSPECIFIED;
    std::net::TcpListener::bind((any, port)).is_ok() && std::net::UdpSocket::bind((any, port)).is_ok()
}

fn owner_of(st: &AppState, port: u16, except: Option<&str>) -> Option<String> {
    st.store.read(|d| d.servers.iter().find(|s| Some(s.id.as_str()) != except && of(s).contains(&port)).map(|s| s.name.clone()))
}

/// May a server take this port? `old` are the ports it has already. Users have a range of their own.
pub fn check(st: &AppState, port: u16, except: Option<&str>, old: &[u16], admin: bool) -> ApiResult<()> {
    if port < 1024 {
        return Err(AppError::bad("Pick a port from 1024 up"));
    }
    if let Some(name) = owner_of(st, port, except) {
        // Another user's server name is none of their business.
        return Err(AppError::conflict(if admin { format!("Port {port} is already used by {name}") } else { format!("Port {port} is already used by another server") }));
    }
    if old.contains(&port) {
        return Ok(());
    }
    if !admin {
        let (a, b) = st.store.read(|d| d.settings.user_ports);
        if !(a..=b).contains(&port) {
            return Err(AppError::bad(format!("Pick a port from {a} to {b}")));
        }
    }
    if other_app(port) {
        return Err(AppError::conflict(format!("Port {port} belongs to another Docker app on this computer, even while that app is off")));
    }
    if !open_here(port) {
        return Err(AppError::conflict(format!("Port {port} is already used by another program on this computer")));
    }
    Ok(())
}

/// `count` free ports in a row. Admins get the game's usual port when it's free.
pub fn free(st: &AppState, usual: u16, count: u16, admin: bool, taken: &[u16]) -> ApiResult<u16> {
    let (first, last) = if admin { (usual, usual.saturating_add(2000)) } else { st.store.read(|d| d.settings.user_ports) };
    let used: std::collections::HashSet<u16> = st.store.read(|d| d.servers.iter().flat_map(of).collect());
    let count = count.max(1);
    (first..=last.saturating_sub(count - 1))
        .step_by(count as usize)
        .find(|p| (*p..*p + count).all(|q| !used.contains(&q) && !taken.contains(&q) && open_here(q)))
        .ok_or_else(|| AppError::conflict("There's no free port left. Ask an admin to make the port range bigger."))
}

/// A server's usual port: the one players' games fill in by themselves.
pub fn usual(edition: Edition, flavor: &str) -> (u16, u16) {
    if crate::flavors::bedrock_ports(edition, flavor) { (19132, 2) } else { (25565, 1) }
}
