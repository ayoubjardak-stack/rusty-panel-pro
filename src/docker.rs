//! Containers: every server, and every step that sets one up, runs in a Docker container of its own.
//!
//! What a container gets: the server's own folder at /data, the memory and CPU it was given, its
//! ports, and nothing else. It runs as the server's own Linux user with every special right taken
//! away, its system files can't be changed, and it never sees Docker or the panel.
//!
//! Servers keep running while the panel restarts. The panel finds them again by their label.

use crate::runtime::{Lines, Runtime};
use crate::store::anyhow_lite::Result;
use bollard::container::LogOutput;
use bollard::models::*;
use bollard::query_parameters::*;
use bollard::Docker;
use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncWrite, AsyncWriteExt};

/// Marks the containers this panel made. The value is the server's id.
pub const LABEL: &str = "rustypanelpro.server";
/// Which panel made it, so that two panels on one computer leave each other's servers alone.
const PANEL: &str = "rustypanelpro.panel";
/// "server", "step" for one that sets a server up, or "helper" for an extension's program next to one.
const KIND: &str = "rustypanelpro.kind";
/// The network of servers. Containers on it can't reach each other.
const NETWORK: &str = "rustypanelpro";

pub type Input = Pin<Box<dyn AsyncWrite + Send>>;

/// The panel's own runtime. Work on files happens in threads that can't reach Docker, so they
/// ask this one to do it.
static MAIN: OnceLock<tokio::runtime::Handle> = OnceLock::new();
static DATA: OnceLock<(PathBuf, String)> = OnceLock::new();

/// Called once at the start, from the panel's main runtime.
pub fn init(data_dir: &Path, panel_id: &str) {
    let _ = MAIN.set(tokio::runtime::Handle::current());
    let full = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf());
    let _ = DATA.set((full, panel_id.to_string()));
}

/// Do something as the panel itself, also when called from a server's file thread.
pub async fn on_main<T: Send + 'static>(f: impl std::future::Future<Output = T> + Send + 'static) -> Result<T> {
    Ok(MAIN.get().ok_or("the panel isn't ready")?.spawn(f).await?)
}

fn panel_id() -> &'static str {
    DATA.get().map(|d| d.1.as_str()).unwrap_or("")
}

/// The full path of something in the data folder, as Docker needs it.
pub fn full_path(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

pub fn client() -> Result<Docker> {
    static CLIENT: Mutex<Option<Docker>> = Mutex::new(None);
    let mut c = CLIENT.lock().unwrap();
    if c.is_none() {
        *c = Some(Docker::connect_with_defaults().map_err(|e| explain(&e))?);
    }
    Ok(c.clone().unwrap())
}

/// Docker's errors in plain words.
fn explain(e: &bollard::errors::Error) -> String {
    use bollard::errors::Error::DockerResponseServerError;
    match e {
        DockerResponseServerError { message, .. } => {
            let m = message.trim();
            if m.contains("port is already allocated") || m.contains("address already in use") {
                let port = m.split([':', ' ', '/']).filter_map(|w| w.parse::<u16>().ok()).find(|p| *p > 0).map(|p| format!(" {p}")).unwrap_or_default();
                return format!("port{port} is already used by another program on this computer. Pick another port in Config");
            }
            if m.contains("no matching manifest") {
                return "this kind of server has no version for this computer's processor".into();
            }
            m.chars().take(400).collect()
        }
        _ => {
            let text = crate::install::error_chain(e);
            if text.contains("No such file") || text.contains("refused") || text.contains("not found") || text.contains("connect") {
                "Docker isn't running on this computer. Start it with: sudo systemctl start docker".into()
            } else {
                text
            }
        }
    }
}

fn nice(e: bollard::errors::Error) -> Box<dyn std::error::Error + Send + Sync> {
    explain(&e).into()
}

// ---------- what this computer can do ----------

#[derive(Clone, Debug, serde::Serialize)]
pub struct Host {
    pub version: String,
    /// False on some small ARM computers until it's turned on at boot.
    pub memory_limit: bool,
    pub cpu_limit: bool,
    pub cpus: u32,
    pub memory: u64,
}

pub async fn host() -> Result<Host> {
    static SEEN: Mutex<Option<(Instant, Host)>> = Mutex::new(None);
    if let Some((at, h)) = SEEN.lock().unwrap().as_ref() {
        if at.elapsed() < Duration::from_secs(60) {
            return Ok(h.clone());
        }
    }
    let i = client()?.info().await.map_err(nice)?;
    let h = Host {
        version: i.server_version.unwrap_or_default(),
        memory_limit: i.memory_limit.unwrap_or(false),
        cpu_limit: i.cpu_cfs_quota.unwrap_or(false),
        cpus: i.ncpu.unwrap_or(1).max(1) as u32,
        memory: i.mem_total.unwrap_or(0).max(0) as u64,
    };
    *SEEN.lock().unwrap() = Some((Instant::now(), h.clone()));
    Ok(h)
}

/// This computer's processor, the way game packs name it.
pub const ARCH: &str = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };

// ---------- images ----------

/// Is this something Docker can take as the name of an image?
pub fn image_ok(name: &str) -> bool {
    !name.is_empty() && name.len() < 200 && name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-/:@".contains(c)) && !name.contains("..") && !name.contains("//")
}

/// Make sure an image is here. With `refresh`, also get its newest build.
pub async fn ensure_image(image: &str, refresh: bool, rt: &Runtime) -> Result<()> {
    let d = client()?;
    let here = match d.inspect_image(image, None::<bollard::query_parameters::InspectImageOptions>).await {
        Ok(_) => true,
        Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => false,
        Err(e) => return Err(nice(e)),
    };
    if here && !refresh {
        return Ok(());
    }
    if !here {
        rt.push(format!("[Panel] Getting {image} from Docker's library. It's kept for your other servers too..."));
    }
    match pull(&d, image, &|l| rt.push(l), &|| rt.cancel_requested()).await {
        Ok(()) => Ok(()),
        Err(e) if e.to_string() == crate::install::CANCELLED => Err(e),
        // An older copy still works when the library can't be reached.
        Err(e) if here => {
            rt.push(format!("[Panel] Couldn't check for a newer {image} ({e}). Using the one that's here."));
            Ok(())
        }
        Err(e) => Err(format!("couldn't get {image}: {e}").into()),
    }
}

async fn pull(d: &Docker, image: &str, say: &(dyn Fn(String) + Sync), cancelled: &(dyn Fn() -> bool + Sync)) -> Result<()> {
    let (name, tag) = match image.rsplit_once(':') {
        Some((n, t)) if !t.contains('/') && !image.contains('@') => (n, t),
        _ => (image, if image.contains('@') { "" } else { "latest" }),
    };
    let mut o = CreateImageOptionsBuilder::new().from_image(name);
    if !tag.is_empty() {
        o = o.tag(tag);
    }
    let mut s = d.create_image(Some(o.build()), None, None);
    let mut layers: HashMap<String, (i64, i64)> = HashMap::new();
    let mut last = Instant::now();
    loop {
        let next = match tokio::time::timeout(Duration::from_millis(500), s.next()).await {
            Ok(None) => return Ok(()),
            Ok(Some(x)) => Some(x.map_err(nice)?),
            Err(_) => None,
        };
        if cancelled() {
            return Err(crate::install::CANCELLED.into());
        }
        let Some(x) = next else { continue };
        if let Some(m) = x.error_detail.and_then(|e| e.message) {
            return Err(explain(&bollard::errors::Error::DockerResponseServerError { status_code: 500, message: m }).into());
        }
        if let (Some(id), Some(p), Some("Downloading")) = (x.id, x.progress_detail, x.status.as_deref()) {
            if let (Some(c), Some(t)) = (p.current, p.total) {
                layers.insert(id, (c, t));
            }
        }
        if last.elapsed() > Duration::from_secs(3) && !layers.is_empty() {
            last = Instant::now();
            let (c, t) = layers.values().fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
            say(format!("[Panel] Downloaded {} of {} MB", crate::install::mb(c.max(0) as u64), crate::install::mb(t.max(0) as u64)));
        }
    }
}

// ---------- making containers ----------

/// A port on the computer that leads to the same (or a fixed) port in the container.
#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub host: u16,
    pub inside: u16,
    pub udp: bool,
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub server: String,
    pub image: String,
    pub uid: u32,
    /// The program and its arguments.
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// The server's folder, seen as /data.
    pub dir: PathBuf,
    /// Folders or files it can only read: (on the computer, in the container).
    pub read: Vec<(PathBuf, String)>,
    pub memory_mb: u32,
    /// 100 is one processor core. 0 leaves it open.
    pub cpu: u32,
    pub ports: Vec<Port>,
    /// Shared networks with a proxy: (name, address there).
    pub networks: Vec<(String, String)>,
}

const PIDS: i64 = 4096;

/// A user list with only the server's user in it. Some programs won't start for a user without a name.
fn passwd(uid: u32) -> Result<PathBuf> {
    let dir = DATA.get().ok_or("the panel isn't ready")?.0.join("passwd");
    std::fs::create_dir_all(&dir)?;
    let p = dir.join(uid.to_string());
    let text = format!("root:x:0:0:root:/nowhere:/bin/false\nserver:x:{uid}:{uid}:Server:/data:/bin/sh\n");
    if std::fs::read_to_string(&p).map(|t| t != text).unwrap_or(true) {
        std::fs::write(&p, text)?;
    }
    Ok(p)
}

fn bind(p: &Path, inside: &str, options: &str) -> Result<String> {
    let p = full_path(p).to_string_lossy().to_string();
    if p.contains(':') {
        return Err(format!("the panel's data folder can't have : in its name ({p})").into());
    }
    Ok(format!("{p}:{inside}:{options}"))
}

fn body(s: &Spec, kind: &str, cpus: u32, init: bool) -> Result<ContainerCreateBody> {
    let (first, rest) = s.args.split_first().ok_or("the start command is empty")?;
    let uid = if s.uid == 0 { crate::jail::own_uid() } else { s.uid };
    if uid == 0 {
        return Err("this server has no user of its own, and it's never run as root".into());
    }
    let mut env = vec![("HOME".to_string(), "/data".to_string()), ("USER".into(), "server".into()), ("LANG".into(), "C.UTF-8".into()), ("TERM".into(), "dumb".into())];
    if let Ok(tz) = std::env::var("TZ") {
        env.push(("TZ".into(), tz));
    }
    env.extend(s.env.iter().cloned());
    let mut binds = vec![bind(&s.dir, "/data", "rw,Z")?, bind(&passwd(uid)?, "/etc/passwd", "ro,z")?];
    for (p, inside) in &s.read {
        binds.push(bind(p, inside, "ro,z")?);
    }
    let mut ports: PortMap = HashMap::new();
    for p in &s.ports {
        let b = PortBinding { host_ip: None, host_port: Some(p.host.to_string()) };
        ports.entry(format!("{}/{}", p.inside, if p.udp { "udp" } else { "tcp" })).or_insert_with(|| Some(vec![])).as_mut().unwrap().push(b);
    }
    let memory = s.memory_mb.max(32) as i64 * 1024 * 1024;
    Ok(ContainerCreateBody {
        image: Some(s.image.clone()),
        entrypoint: Some(vec![first.clone()]),
        cmd: Some(rest.to_vec()),
        user: Some(format!("{uid}:{uid}")),
        working_dir: Some("/data".into()),
        env: Some(env.iter().map(|(k, v)| format!("{k}={v}")).collect()),
        open_stdin: Some(kind == "server"),
        stdin_once: Some(false),
        attach_stdin: Some(kind == "server"),
        attach_stdout: Some(true),
        attach_stderr: Some(true),
        // An image can come with a check of its own, made for its own start script.
        healthcheck: Some(bollard::models::HealthConfig { test: Some(vec!["NONE".into()]), ..Default::default() }),
        exposed_ports: Some(ports.keys().cloned().collect()),
        labels: Some(HashMap::from([(LABEL.to_string(), s.server.clone()), (PANEL.to_string(), panel_id().to_string()), (KIND.to_string(), kind.to_string())])),
        host_config: Some(HostConfig {
            binds: Some(binds),
            memory: Some(memory),
            // The same number means no swap on top, so the limit is a real one.
            memory_swap: Some(memory),
            nano_cpus: (s.cpu > 0).then(|| (s.cpu as i64 * 10_000_000).min(cpus as i64 * 1_000_000_000)),
            pids_limit: Some(PIDS),
            cap_drop: Some(vec!["ALL".into()]),
            security_opt: Some(vec!["no-new-privileges".into()]),
            privileged: Some(false),
            readonly_rootfs: Some(true),
            tmpfs: Some(HashMap::from([("/tmp".to_string(), "rw,exec,nosuid,nodev,size=512m,mode=1777".to_string())])),
            init: init.then_some(true),
            port_bindings: Some(ports),
            network_mode: Some(NETWORK.into()),
            userns_mode: Some("host".into()),
            restart_policy: Some(RestartPolicy { name: Some(RestartPolicyNameEnum::NO), maximum_retry_count: None }),
            log_config: Some(HostConfigLogConfig { typ: Some("json-file".into()), config: Some(HashMap::from([("max-size".to_string(), "5m".to_string()), ("max-file".to_string(), "2".to_string())])) }),
            ..Default::default()
        }),
        ..Default::default()
    })
}

/// "rpp-1a2b3c4d": short, and still easy to find in `docker ps`.
pub fn container_name(server: &str) -> String {
    format!("rpp-{}", server.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect::<String>())
}

async fn ensure_network(d: &Docker, name: &str, subnet: Option<&str>, talk: bool) -> Result<()> {
    match d.inspect_network(name, None::<InspectNetworkOptions>).await {
        Ok(_) => return Ok(()),
        Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => {}
        Err(e) => return Err(nice(e)),
    }
    let r = d
        .create_network(NetworkCreateRequest {
            name: name.into(),
            driver: Some("bridge".into()),
            ipam: subnet.map(|s| Ipam { driver: None, config: Some(vec![IpamConfig { subnet: Some(s.into()), ..Default::default() }]), options: None }),
            options: Some(HashMap::from([("com.docker.network.bridge.enable_icc".to_string(), talk.to_string())])),
            labels: Some(HashMap::from([(PANEL.to_string(), panel_id().to_string())])),
            ..Default::default()
        })
        .await;
    match r {
        Ok(_) | Err(bollard::errors::Error::DockerResponseServerError { status_code: 409, .. }) => Ok(()),
        Err(e) => Err(nice(e)),
    }
}

/// The addresses of the servers' own containers, as far as known: (network, bits).
static SERVER_NET: Mutex<Option<(u32, u32)>> = Mutex::new(None);

/// Does this request come from inside a server's container? Its word about others counts for nothing.
pub fn from_a_server(ip: &std::net::Ipv4Addr) -> bool {
    let n = u32::from(*ip);
    (n & 0xffff_0000) == 0x0ad5_0000 || SERVER_NET.lock().unwrap().is_some_and(|(net, mask)| n & mask == net)
}

/// Find out which addresses Docker gives to servers.
pub async fn learn_addresses() {
    let Ok(d) = client() else { return };
    let Ok(n) = d.inspect_network(NETWORK, None::<InspectNetworkOptions>).await else { return };
    let subnet = n.ipam.and_then(|i| i.config).into_iter().flatten().find_map(|c| c.subnet.as_deref().and_then(subnet_of));
    if subnet.is_some() {
        *SERVER_NET.lock().unwrap() = subnet;
    }
}

fn subnet_of(s: &str) -> Option<(u32, u32)> {
    let (ip, bits) = s.split_once('/')?;
    let (ip, bits): (std::net::Ipv4Addr, u32) = (ip.parse().ok()?, bits.parse().ok().filter(|b| (1..=32).contains(b))?);
    let mask = u32::MAX << (32 - bits);
    Some((u32::from(ip) & mask, mask))
}

/// The network a proxy shares with the servers behind it, and nobody else.
pub fn proxy_network(index: u8) -> (String, String) {
    (format!("rustypanelpro-proxy-{}-{index}", panel_id()), format!("10.213.{index}.0/24"))
}
/// Address number `n` (2 to 254) on a proxy's network.
pub fn proxy_address(index: u8, n: u8) -> String {
    format!("10.213.{index}.{n}")
}

/// Put a server that's already running on a proxy's network too.
pub async fn connect(server: &str, network: (String, String), address: &str) -> Result<()> {
    let d = client()?;
    ensure_network(&d, &network.0, Some(&network.1), true).await?;
    let settings = EndpointSettings { ipam_config: Some(EndpointIpamConfig { ipv4_address: Some(address.into()), ..Default::default() }), ..Default::default() };
    match d.connect_network(&network.0, NetworkConnectRequest { container: container_name(server), endpoint_config: Some(settings) }).await {
        Ok(()) => Ok(()),
        // It's there already, or it isn't running.
        Err(bollard::errors::Error::DockerResponseServerError { status_code: 403 | 404 | 409, .. }) => Ok(()),
        Err(e) => Err(nice(e)),
    }
}

async fn create(d: &Docker, s: &Spec, kind: &str, name: &str) -> Result<String> {
    ensure_network(d, NETWORK, None, false).await?;
    if SERVER_NET.lock().unwrap().is_none() {
        learn_addresses().await;
    }
    remove(d, name).await?;
    let cpus = host().await?.cpus;
    let mut init = true;
    let id = loop {
        let made = d.create_container(Some(CreateContainerOptionsBuilder::new().name(name).build()), body(s, kind, cpus, init)?).await;
        match made {
            Ok(c) => break c.id,
            // Some Linux systems ship Docker without its small helper that cleans up ended programs.
            Err(e) if init && e.to_string().contains("docker-init") => init = false,
            Err(e) => return Err(nice(e)),
        }
    };
    for (net, address) in &s.networks {
        let index: u8 = address.split('.').nth(2).and_then(|n| n.parse().ok()).unwrap_or(0);
        ensure_network(d, net, Some(&proxy_network(index).1), true).await?;
        let settings = EndpointSettings { ipam_config: Some(EndpointIpamConfig { ipv4_address: Some(address.clone()), ..Default::default() }), ..Default::default() };
        d.connect_network(net, NetworkConnectRequest { container: id.clone(), endpoint_config: Some(settings) }).await.map_err(nice)?;
    }
    Ok(id)
}

/// Take a container away, if it's there.
async fn remove(d: &Docker, name: &str) -> Result<()> {
    for _ in 0..40 {
        match d.remove_container(name, Some(RemoveContainerOptionsBuilder::new().force(true).v(true).build())).await {
            Ok(()) | Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => return Ok(()),
            // Docker is already removing it.
            Err(bollard::errors::Error::DockerResponseServerError { status_code: 409, .. }) => tokio::time::sleep(Duration::from_millis(250)).await,
            Err(e) => return Err(nice(e)),
        }
    }
    Err("Docker is still removing the old container. Try again in a moment.".into())
}

// ---------- running servers ----------

/// A container the panel is attached to.
pub struct Attached {
    pub id: String,
    pub input: Input,
    pub out: Lines<tokio::io::DuplexStream>,
    pub err: Lines<tokio::io::DuplexStream>,
}

async fn attach(d: &Docker, id: &str, typed: bool) -> Result<Attached> {
    let o = AttachContainerOptionsBuilder::new().stream(true).stdin(typed).stdout(true).stderr(true).build();
    let mut a = d.attach_container(id, Some(o)).await.map_err(nice)?;
    let ((mut otx, orx), (mut etx, erx)) = (tokio::io::duplex(256 * 1024), tokio::io::duplex(256 * 1024));
    tokio::spawn(async move {
        while let Some(Ok(x)) = a.output.next().await {
            let r = match x {
                LogOutput::StdErr { message } => etx.write_all(&message).await,
                LogOutput::StdOut { message } | LogOutput::Console { message } => otx.write_all(&message).await,
                LogOutput::StdIn { .. } => Ok(()),
            };
            if r.is_err() {
                break;
            }
        }
    });
    Ok(Attached { id: id.to_string(), input: a.input, out: Lines::new(orx), err: Lines::new(erx) })
}

/// Make the server's container and start it.
pub async fn start(s: &Spec) -> Result<Attached> {
    let d = client()?;
    let name = container_name(&s.server);
    let id = create(&d, s, "server", &name).await?;
    let go = async {
        // Attached first, so not even the first line is missed.
        let a = attach(&d, &id, true).await?;
        d.start_container(&id, None::<StartContainerOptions>).await.map_err(nice)?;
        Ok(a)
    };
    match go.await {
        Ok(a) => Ok(a),
        Err(e) => {
            let _ = remove(&d, &name).await;
            Err(e)
        }
    }
}

/// How a container ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ended {
    pub code: Option<i32>,
    pub out_of_memory: bool,
}

/// Wait until it ends, then take it away.
pub async fn wait(id: &str) -> Ended {
    let mut lost = 0;
    let mut code = None;
    loop {
        let Ok(d) = client() else { break };
        let mut s = d.wait_container(id, None::<WaitContainerOptions>);
        match s.next().await {
            Some(Ok(r)) => {
                code = Some(r.status_code as i32);
                break;
            }
            Some(Err(bollard::errors::Error::DockerContainerWaitError { code: c, .. })) => {
                code = Some(c as i32);
                break;
            }
            Some(Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. })) => break,
            // Docker itself is restarting. With live restore the server can still be there.
            _ => {
                lost += 1;
                if lost > 60 {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
    finish(id, code).await
}

async fn finish(id: &str, code: Option<i32>) -> Ended {
    let mut end = Ended { code, out_of_memory: false };
    if let Ok(d) = client() {
        if let Ok(i) = d.inspect_container(id, None::<InspectContainerOptions>).await {
            end.out_of_memory = i.state.as_ref().and_then(|s| s.oom_killed).unwrap_or(false);
            end.code = end.code.or(i.state.and_then(|s| s.exit_code).map(|c| c as i32));
        }
        let _ = remove(&d, id).await;
    }
    end
}

pub async fn signal(id: &str, signal: &str) -> Result<()> {
    client()?.kill_container(id, Some(KillContainerOptionsBuilder::new().signal(signal).build())).await.map_err(nice)
}

/// The container's address, which only this computer can reach.
pub async fn address(id: &str) -> Option<String> {
    let i = client().ok()?.inspect_container(id, None::<InspectContainerOptions>).await.ok()?;
    i.network_settings?.networks?.get(NETWORK)?.ip_address.clone().filter(|a| !a.is_empty())
}

/// Memory without the files Linux keeps ready, which it gives back when needed.
fn used_memory(m: &ContainerMemoryStats) -> u64 {
    let s = m.stats.as_ref();
    let cache = s.and_then(|s| s.get("inactive_file").or_else(|| s.get("total_inactive_file"))).copied().unwrap_or(0);
    m.usage.unwrap_or(0).saturating_sub(cache)
}

fn cpu_percent(now: &ContainerCpuStats, before: &ContainerCpuStats) -> f32 {
    let total = |c: &ContainerCpuStats| c.cpu_usage.as_ref().and_then(|u| u.total_usage).unwrap_or(0) as f64;
    let system = |c: &ContainerCpuStats| c.system_cpu_usage.unwrap_or(0) as f64;
    let (used, passed) = (total(now) - total(before), system(now) - system(before));
    if used <= 0.0 || passed <= 0.0 || system(before) == 0.0 { 0.0 } else { (used / passed * now.online_cpus.unwrap_or(1).max(1) as f64 * 100.0) as f32 }
}

/// Keep `usage` (CPU in percent of one core, memory in bytes) up to date until the container ends.
pub async fn watch(id: &str, usage: impl Fn(f32, u64)) {
    let Ok(d) = client() else { return };
    let mut s = d.stats(id, Some(StatsOptionsBuilder::new().stream(true).build()));
    while let Some(Ok(x)) = s.next().await {
        let cpu = match (&x.cpu_stats, &x.precpu_stats) {
            (Some(a), Some(b)) => cpu_percent(a, b),
            _ => 0.0,
        };
        usage(cpu, x.memory_stats.as_ref().map(used_memory).unwrap_or(0));
    }
}

/// A server that was there when the panel started.
pub enum Found {
    /// Still running: (attached, when it started, its last lines).
    Running(Attached, i64, Vec<String>),
    /// It ended while the panel was off.
    Ended(Ended),
}

/// The ports that other apps' containers open on this computer, also the ones that are off.
pub async fn ports_of_others() -> Result<std::collections::HashSet<u16>> {
    let d = client()?;
    let mut out = std::collections::HashSet::new();
    for c in d.list_containers(Some(ListContainersOptionsBuilder::new().all(true).build())).await.map_err(nice)? {
        let ours = c.labels.as_ref().and_then(|l| l.get(PANEL)).is_some_and(|p| p == panel_id());
        let (Some(id), false) = (c.id, ours) else { continue };
        // It can be gone by now.
        let Ok(x) = d.inspect_container(&id, None::<InspectContainerOptions>).await else { continue };
        for b in x.host_config.and_then(|h| h.port_bindings).unwrap_or_default().into_values().flatten().flatten() {
            out.extend(b.host_port.iter().flat_map(|p| port_range(p)));
        }
    }
    Ok(out)
}

/// "8443", or a range like "25500-25600".
fn port_range(p: &str) -> Vec<u16> {
    let (a, b) = p.split_once('-').unwrap_or((p, p));
    match (a.trim().parse::<u16>(), b.trim().parse::<u16>()) {
        (Ok(a), Ok(b)) if a > 0 => (a..=b).collect(),
        _ => vec![],
    }
}

/// Look for this panel's servers. Steps that were cut off are taken away.
pub async fn find_running() -> Result<Vec<(String, Found)>> {
    let d = client()?;
    let filters = HashMap::from([("label".to_string(), vec![format!("{PANEL}={}", panel_id())])]);
    let all = d.list_containers(Some(ListContainersOptionsBuilder::new().all(true).filters(&filters).build())).await.map_err(nice)?;
    let mut out = Vec::new();
    for c in all {
        let (Some(id), Some(labels)) = (c.id, c.labels) else { continue };
        let server = labels.get(LABEL).cloned().unwrap_or_default();
        // A helper stays with its server. extensions::helpers looks after those.
        if labels.get(KIND).map(String::as_str) == Some("helper") {
            continue;
        }
        if labels.get(KIND).map(String::as_str) != Some("server") {
            let _ = remove(&d, &id).await;
            continue;
        }
        let state = d.inspect_container(&id, None::<InspectContainerOptions>).await.map_err(nice)?.state.unwrap_or_default();
        if !state.running.unwrap_or(false) {
            out.push((server, Found::Ended(finish(&id, None).await)));
            continue;
        }
        let started = state.started_at.and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok()).map(|t| t.timestamp()).unwrap_or_else(|| chrono::Utc::now().timestamp());
        let mut lines = Vec::new();
        let mut log = d.logs(&id, Some(LogsOptionsBuilder::new().stdout(true).stderr(true).tail("400").build()));
        while let Some(Ok(l)) = log.next().await {
            let text = String::from_utf8_lossy(&l.into_bytes()).to_string();
            lines.extend(text.lines().map(|l| l.rsplit('\r').next().unwrap_or(l).to_string()));
        }
        out.push((server, Found::Running(attach(&d, &id, true).await?, started, lines)));
    }
    Ok(out)
}

/// Take a deleted server's container away.
pub async fn forget(server: &str) {
    if let Ok(d) = client() {
        let _ = remove(&d, &container_name(server)).await;
    }
}

pub async fn forget_network(index: u8) {
    if let Ok(d) = client() {
        let name = proxy_network(index).0;
        // Servers that were behind the proxy can still be running. They keep their other network.
        if let Ok(n) = d.inspect_network(&name, None::<InspectNetworkOptions>).await {
            for id in n.containers.unwrap_or_default().into_keys() {
                let _ = d.disconnect_network(&name, NetworkDisconnectRequest { container: id, force: Some(true) }).await;
            }
        }
        let _ = d.remove_network(&name).await;
    }
}

// ---------- helpers: an extension's program next to a server ----------

const EXTENSION: &str = "rustypanelpro.extension";
/// The server's container whose network it shares.
const BESIDE: &str = "rustypanelpro.beside";
/// Changes when the helper has to be made again.
const SETUP: &str = "rustypanelpro.setup";

/// A helper to run. It has its own file system, memory limit and processes, and only the server's
/// network: inside, 127.0.0.1 is that server and no other, and never this computer.
#[derive(Clone, Debug)]
pub struct Helper {
    pub extension: String,
    pub server: String,
    /// The id of the running server's container.
    pub beside: String,
    pub image: String,
    pub uid: u32,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Secrets: (the file on the computer, its name).
    pub secrets: Vec<(PathBuf, String)>,
    pub memory_mb: u32,
    pub setup: String,
}

/// A helper's container, as it is now.
#[derive(Clone, Debug)]
pub struct HelperSeen {
    pub id: String,
    pub extension: String,
    pub server: String,
    pub beside: String,
    pub setup: String,
    pub running: bool,
}

pub fn helper_name(server: &str, extension: &str) -> String {
    format!("{}-x-{extension}", container_name(server))
}

fn helper_body(h: &Helper, volumes: &[String]) -> Result<ContainerCreateBody> {
    let uid = if h.uid == 0 { crate::jail::own_uid() } else { h.uid };
    if uid == 0 {
        return Err("a helper is never run as root".into());
    }
    let mut env = vec![("HOME".to_string(), "/tmp".to_string()), ("TERM".into(), "dumb".into())];
    env.extend(h.env.iter().cloned());
    let mut binds = vec![bind(&passwd(uid)?, "/etc/passwd", "ro,z")?];
    for (file, name) in &h.secrets {
        binds.push(bind(file, &format!("/run/secrets/{name}"), "ro,z")?);
        env.push((format!("{name}_FILE"), format!("/run/secrets/{name}")));
    }
    let memory = h.memory_mb.max(32) as i64 * 1024 * 1024;
    // The image's own volumes would be folders on the disk with no limit, so they're in memory.
    let mut tmpfs = HashMap::from([("/tmp".to_string(), "rw,noexec,nosuid,nodev,size=32m,mode=1777".to_string())]);
    tmpfs.extend(volumes.iter().filter(|v| v.starts_with('/') && v.len() > 1).map(|v| (v.clone(), "rw,noexec,nosuid,nodev,size=16m,mode=1777".to_string())));
    Ok(ContainerCreateBody {
        image: Some(h.image.clone()),
        cmd: (!h.args.is_empty()).then(|| h.args.clone()),
        user: Some(format!("{uid}:{uid}")),
        env: Some(env.iter().map(|(k, v)| format!("{k}={v}")).collect()),
        healthcheck: Some(bollard::models::HealthConfig { test: Some(vec!["NONE".into()]), ..Default::default() }),
        labels: Some(
            [(LABEL, h.server.as_str()), (PANEL, panel_id()), (KIND, "helper"), (EXTENSION, &h.extension), (BESIDE, &h.beside), (SETUP, &h.setup)]
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .into(),
        ),
        host_config: Some(HostConfig {
            binds: Some(binds),
            memory: Some(memory),
            memory_swap: Some(memory),
            nano_cpus: Some(1_000_000_000),
            pids_limit: Some(256),
            cap_drop: Some(vec!["ALL".into()]),
            security_opt: Some(vec!["no-new-privileges".into()]),
            privileged: Some(false),
            readonly_rootfs: Some(true),
            tmpfs: Some(tmpfs),
            network_mode: Some(format!("container:{}", h.beside)),
            userns_mode: Some("host".into()),
            restart_policy: Some(RestartPolicy { name: Some(RestartPolicyNameEnum::NO), maximum_retry_count: None }),
            log_config: Some(HostConfigLogConfig { typ: Some("json-file".into()), config: Some(HashMap::from([("max-size".to_string(), "1m".to_string()), ("max-file".to_string(), "1".to_string())])) }),
            ..Default::default()
        }),
        ..Default::default()
    })
}

/// Every helper this panel made, also the ones that ended.
pub async fn helpers() -> Result<Vec<HelperSeen>> {
    let filters = HashMap::from([("label".to_string(), vec![format!("{PANEL}={}", panel_id()), format!("{KIND}=helper")])]);
    let all = client()?.list_containers(Some(ListContainersOptionsBuilder::new().all(true).filters(&filters).build())).await.map_err(nice)?;
    Ok(all
        .into_iter()
        .filter_map(|c| {
            let l = c.labels?;
            let of = |k: &str| l.get(k).cloned().unwrap_or_default();
            Some(HelperSeen { id: c.id?, extension: of(EXTENSION), server: of(LABEL), beside: of(BESIDE), setup: of(SETUP), running: c.state.is_some_and(|s| s.to_string() == "running") })
        })
        .collect())
}

pub async fn has_image(image: &str) -> Result<bool> {
    match client()?.inspect_image(image, None::<InspectImageOptions>).await {
        Ok(_) => Ok(true),
        Err(bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }) => Ok(false),
        Err(e) => Err(nice(e)),
    }
}

/// Get an image's newest build, without a console to show the progress in.
pub async fn fetch_image(image: &str) -> Result<()> {
    pull(&client()?, image, &|_| (), &|| false).await
}

pub async fn start_helper(h: &Helper) -> Result<()> {
    let d = client()?;
    let image = d.inspect_image(&h.image, None::<InspectImageOptions>).await.map_err(nice)?;
    let volumes: Vec<String> = image.config.and_then(|c| c.volumes).map(|v| v.into_iter().map(|v| v.to_string()).collect()).unwrap_or_default();
    let name = helper_name(&h.server, &h.extension);
    remove(&d, &name).await?;
    let id = d.create_container(Some(CreateContainerOptionsBuilder::new().name(&name).build()), helper_body(h, &volumes)?).await.map_err(nice)?.id;
    if let Err(e) = d.start_container(&id, None::<StartContainerOptions>).await {
        let _ = remove(&d, &id).await;
        return Err(nice(e));
    }
    Ok(())
}

pub async fn remove_helper(id: &str) -> Result<()> {
    remove(&client()?, id).await
}

/// The last lines a helper wrote. None when it has no container.
pub async fn helper_log(name: &str, lines: usize) -> Option<Vec<String>> {
    let d = client().ok()?;
    d.inspect_container(name, None::<InspectContainerOptions>).await.ok()?;
    let mut log = d.logs(name, Some(LogsOptionsBuilder::new().stdout(true).stderr(true).tail(&lines.to_string()).build()));
    let mut out = Vec::new();
    while let Some(Ok(l)) = log.next().await {
        out.extend(String::from_utf8_lossy(&l.into_bytes()).lines().map(|l| l.chars().take(2000).collect::<String>()));
    }
    Some(out)
}

// ---------- steps that set a server up ----------

/// Run a program in the server's folder until it ends, and show what it prints. Returns its normal
/// output when `capture` is on. Works from a server's file thread too.
pub async fn step(rt: &Arc<Runtime>, s: Spec, capture: bool) -> Result<String> {
    let rt = rt.clone();
    on_main(async move { step_here(&rt, s, capture).await }).await?
}

async fn step_here(rt: &Arc<Runtime>, s: Spec, capture: bool) -> Result<String> {
    let d = client()?;
    let shown: String = s.args.iter().map(|a| a.rsplit('/').next().unwrap_or(a)).filter(|a| !a.starts_with("--")).take(4).collect::<Vec<_>>().join(" ");
    let name = format!("{}-step", container_name(&s.server));
    let id = create(&d, &s, "step", &name).await?;
    // Nothing can be typed in a step, so a question gets an end instead of waiting forever.
    let mut a = match attach(&d, &id, false).await {
        Ok(a) => a,
        Err(e) => {
            let _ = remove(&d, &id).await;
            return Err(e);
        }
    };
    if let Err(e) = d.start_container(&id, None::<StartContainerOptions>).await {
        let _ = remove(&d, &id).await;
        return Err(nice(e));
    }
    let ended = wait(&id);
    tokio::pin!(ended);
    let mut captured = String::new();
    let (mut out_open, mut err_open, mut end) = (true, true, None);
    while out_open || err_open || end.is_none() {
        tokio::select! {
            l = a.out.next(), if out_open => match l {
                Some(l) if capture => if captured.len() < 20_000_000 { captured.push_str(&l); captured.push('\n'); },
                Some(l) => if !l.trim().is_empty() { rt.push(l); },
                None => out_open = false,
            },
            l = a.err.next(), if err_open => match l {
                Some(l) => if !l.trim().is_empty() { rt.push(l); },
                None => err_open = false,
            },
            e = &mut ended, if end.is_none() => end = Some(e),
            _ = tokio::time::sleep(Duration::from_millis(300)) => {}
        }
        if rt.cancel_requested() && end.is_none() {
            let _ = remove(&d, &id).await;
            return Err(crate::install::CANCELLED.into());
        }
    }
    let end = end.unwrap();
    match end.code {
        Some(0) => Ok(captured),
        _ if end.out_of_memory || end.code == Some(137) => Err(format!("\"{shown}\" ran out of memory. Give this server more memory in Config, then try again.").into()),
        c => Err(format!("\"{shown}\" didn't work (exit code {}). The lines above say why.", c.unwrap_or(-1)).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_names() {
        for ok in ["eclipse-temurin:21-jre", "ghcr.io/me/game:1.0", "debian", "a/b@sha256:0123"] {
            assert!(image_ok(ok), "{ok}");
        }
        for bad in ["", "-v", "a b", "a;rm", "../x", "a//b", "$(x)"] {
            assert!(!image_ok(bad), "{bad}");
        }
    }

    #[test]
    fn ports_of_other_apps() {
        assert_eq!(port_range("8443"), [8443]);
        assert_eq!(port_range("25500-25502"), [25500, 25501, 25502]);
        assert!(port_range("").is_empty() && port_range("x").is_empty());
    }

    #[test]
    fn a_server_container_is_locked_down() {
        let _ = DATA.set((std::env::temp_dir().join("rpp-docker-test"), "t".into()));
        let mut s = Spec { server: "1a2b3c4d-5e6f".into(), image: "x".into(), uid: 1_900_000_009, args: vec!["java".into(), "-jar".into(), "server.jar".into()], env: vec![], dir: std::env::temp_dir(), read: vec![], memory_mb: 1024, cpu: 150, ports: vec![Port { host: 25565, inside: 25565, udp: false }, Port { host: 25565, inside: 25565, udp: true }], networks: vec![] };
        let b = body(&s, "server", 4, true).unwrap();
        let h = b.host_config.unwrap();
        assert_eq!((h.memory, h.memory_swap, h.nano_cpus), (Some(1 << 30), Some(1 << 30), Some(1_500_000_000)));
        assert_eq!(h.cap_drop.unwrap(), ["ALL"]);
        assert_eq!(b.user.as_deref(), Some("1900000009:1900000009"));
        assert!(h.readonly_rootfs == Some(true) && h.privileged == Some(false) && h.port_bindings.unwrap().len() == 2);
        assert!(h.binds.unwrap().iter().all(|b| !b.contains("docker.sock")));
        // More than the computer has is all of it, because Docker refuses more.
        s.cpu = 1600;
        assert_eq!(body(&s, "server", 4, true).unwrap().host_config.unwrap().nano_cpus, Some(4_000_000_000));
        if crate::jail::is_root() {
            s.uid = 0;
            assert!(body(&s, "server", 4, true).is_err(), "never as root");
        }
        assert_eq!(container_name(&s.server), "rpp-1a2b3c4d");
    }

    #[test]
    fn a_helper_is_locked_down_too() {
        let _ = DATA.set((std::env::temp_dir().join("rpp-docker-test"), "t".into()));
        let h = Helper { extension: "playit".into(), server: "1a2b3c4d-5e6f".into(), beside: "abc".into(), image: "x".into(), uid: 1_900_000_009, args: vec![], env: vec![], secrets: vec![(std::env::temp_dir(), "KEY".into())], memory_mb: 128, setup: "1".into() };
        let b = helper_body(&h, &["/var/lib/x".into(), "/".into()]).unwrap();
        let c = b.host_config.unwrap();
        // Its network is the server's own, so it opens no ports and sees no other server.
        assert_eq!(c.network_mode.as_deref(), Some("container:abc"));
        assert!(c.port_bindings.is_none() && c.cap_drop.unwrap() == ["ALL"] && c.readonly_rootfs == Some(true) && c.privileged == Some(false));
        assert_eq!((c.memory, c.memory_swap, c.pids_limit), (Some(128 << 20), Some(128 << 20), Some(256)));
        assert_eq!(b.user.as_deref(), Some("1900000009:1900000009"));
        assert!(b.env.unwrap().contains(&"KEY_FILE=/run/secrets/KEY".to_string()));
        assert!(c.binds.unwrap().iter().all(|b| b.ends_with(":ro,z") && !b.contains("docker.sock")));
        let t = c.tmpfs.unwrap();
        assert!(t.contains_key("/var/lib/x") && !t.contains_key("/"));
        assert_ne!(helper_name(&h.server, "step"), format!("{}-step", container_name(&h.server)));
    }
}
