//! Proxies and the servers behind them.
//!
//! Containers can't reach each other. A proxy (Velocity or WaterdogPE) gets one small network
//! together with the servers picked for it, where each has a fixed address, and nothing else is on it.

use crate::runtime::Facts;
use crate::store::{anyhow_lite::Result, ServerConfig};
use crate::AppState;

fn is_proxy(cfg: &ServerConfig) -> bool {
    matches!(cfg.flavor.as_str(), "velocity" | "waterdogpe")
}

/// The proxy's own address on its network. Servers behind it come after.
const PROXY: u8 = 2;

/// Give a proxy its network number, and each server behind it an address that stays the same.
fn number(st: &AppState, proxy: &str) -> Result<ServerConfig> {
    st.store.write(|d| -> std::result::Result<ServerConfig, String> {
        let used: Vec<u8> = d.servers.iter().filter(|s| s.id != proxy).map(|s| s.net).collect();
        let p = d.servers.iter_mut().find(|s| s.id == proxy).ok_or("the proxy is gone")?;
        if p.net == 0 {
            p.net = (1..=250).find(|n| !used.contains(n)).ok_or("there are too many proxies on this panel")?;
        }
        let behind = p.proxy_servers.clone();
        p.net_addresses.retain(|id, _| behind.contains(id));
        for id in behind {
            if !p.net_addresses.contains_key(&id) {
                let n = (PROXY + 1..=250).find(|n| !p.net_addresses.values().any(|v| v == n)).ok_or("there are too many servers behind this proxy")?;
                p.net_addresses.insert(id, n);
            }
        }
        Ok(p.clone())
    })?
    .map_err(Into::into)
}

/// The networks a server needs when it starts: (name, its address). Servers that already run and
/// were just put behind this proxy join its network now.
pub async fn prepare(st: &AppState, cfg: &ServerConfig) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    if is_proxy(cfg) && !cfg.proxy_servers.is_empty() {
        let p = number(st, &cfg.id)?;
        let net = crate::docker::proxy_network(p.net);
        for (id, n) in &p.net_addresses {
            if st.manager.existing(id).and_then(|r| r.container()).is_some() {
                crate::docker::connect(id, net.clone(), &crate::docker::proxy_address(p.net, *n)).await?;
            }
        }
        out.push((net.0, crate::docker::proxy_address(p.net, PROXY)));
    }
    let proxies: Vec<String> = st.store.read(|d| d.servers.iter().filter(|p| is_proxy(p) && p.proxy_servers.contains(&cfg.id)).map(|p| p.id.clone()).collect());
    for id in proxies {
        let p = number(st, &id)?;
        if let Some(n) = p.net_addresses.get(&cfg.id) {
            out.push((crate::docker::proxy_network(p.net).0, crate::docker::proxy_address(p.net, *n)));
        }
    }
    Ok(out)
}

/// Names and addresses of the servers behind a proxy, in order.
pub fn backends(st: &AppState, cfg: &ServerConfig) -> Vec<(String, String)> {
    st.store.read(|d| {
        let Some(p) = d.servers.iter().find(|s| s.id == cfg.id) else { return vec![] };
        p.proxy_servers
            .iter()
            .filter_map(|id| d.servers.iter().find(|s| &s.id == id))
            .map(|s| (s.name.clone(), format!("{}:{}", crate::docker::proxy_address(p.net, p.net_addresses.get(&s.id).copied().unwrap_or(0)), s.port)))
            .collect()
    })
}

/// What this server's settings files need to know about other servers.
pub async fn facts(st: &AppState, cfg: &ServerConfig) -> std::result::Result<Facts, String> {
    let mut f = Facts { behind_waterdog: !crate::api::behind_proxy(st, &cfg.id).is_empty(), ..Default::default() };
    if is_proxy(cfg) {
        f.backends = backends(st, cfg);
    }
    if crate::velocity::can_be_behind(&cfg.flavor) {
        if let Some(proxy) = crate::velocity::proxy_of(st, &cfg.id) {
            let secret = st.jail(&proxy).sync(|dir| crate::velocity::secret(dir)).await?.map_err(|e| format!("Couldn't read the proxy's secret: {e}"))?;
            f.velocity = Some((proxy.name, secret));
        }
    }
    Ok(f)
}
