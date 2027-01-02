//! Rusty Panel Pro: a web panel that runs game servers in containers, for you and your users.

#![recursion_limit = "256"]

mod addons;
mod api;
mod auth;
mod background;
mod backups;
mod bots;
mod cli;
mod curseforge;
mod discord;
mod disks;
mod docker;
mod error;
mod events;
mod extensions;
mod files;
mod flavors;
mod gallery;
mod games;
mod guard;
mod hosting;
mod idle;
mod install;
mod jail;
mod java;
mod limits;
mod links;
mod nbt;
mod network;
mod ops;
mod poggit;
mod ports;
mod proxy;
mod register;
mod runtime;
mod sandbox;
mod store;
mod tls;
mod update;
mod vatonage;
mod velocity;

use axum::extract::DefaultBodyLimit;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::{get, post, put};
use axum::Router;
use std::net::SocketAddr;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Inner {
    pub data_dir: PathBuf,
    pub store: store::Store,
    pub sessions: auth::Sessions,
    pub manager: runtime::Manager,
    pub http: reqwest::Client,
    pub curseforge: curseforge::Cache,
    pub metrics: Mutex<std::collections::HashMap<String, std::collections::VecDeque<background::Sample>>>,
    sys: Mutex<sysinfo::System>,
}

#[derive(Clone)]
pub struct AppState(Arc<Inner>);

impl Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl Inner {
    pub fn server_dir(&self, id: &str) -> PathBuf {
        disks::own_disk(&self.data_dir, id).map(|d| d.join("files")).unwrap_or_else(|| self.data_dir.join("servers").join(id))
    }
    pub fn backup_dir(&self, id: &str) -> PathBuf {
        disks::own_disk(&self.data_dir, id).map(|d| d.join("backups")).unwrap_or_else(|| self.data_dir.join("backups").join(id))
    }
    pub fn server(&self, id: &str) -> error::ApiResult<store::ServerConfig> {
        self.store.read(|d| d.servers.iter().find(|s| s.id == id).cloned()).ok_or_else(|| error::AppError::not_found("No such server"))
    }
    /// What the panel itself remembers about a server, like Bedrock players' Xbox IDs. The server
    /// can't reach it.
    pub fn notes_dir(&self, id: &str) -> PathBuf {
        self.data_dir.join("notes").join(id)
    }
    /// For work on a server's files. See jail.rs.
    pub fn jail(&self, cfg: &store::ServerConfig) -> jail::Jail {
        jail::Jail { server: Some(cfg.id.clone()), ..jail::Jail::new(cfg.uid, docker::full_path(&self.server_dir(&cfg.id))) }
    }
    /// Host CPU %, used and total memory bytes.
    pub fn host_stats(&self) -> (f32, u64, u64) {
        let mut sys = self.sys.lock().unwrap();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        (sys.global_cpu_usage(), sys.used_memory(), sys.total_memory())
    }
}

macro_rules! png {
    ($path:literal) => {
        get(|| async { ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "no-cache")], &include_bytes!(concat!("../web/", $path))[..]).into_response() })
    };
}

macro_rules! asset {
    ($path:literal, $mime:literal) => {
        get(|| async { ([(header::CONTENT_TYPE, $mime), (header::CACHE_CONTROL, "no-cache")], include_str!(concat!("../web/", $path))).into_response() })
    };
}

/// Write changes made through the API to the audit log: who, what, and on which server.
async fn audit_layer(axum::extract::State(st): axum::extract::State<AppState>, req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    let method = req.method().as_str().to_string();
    let path = req.extensions().get::<axum::extract::OriginalUri>().map(|u| u.path().to_string()).unwrap_or_else(|| req.uri().path().to_string());
    let who = if method == "GET" { None } else { auth::username_for(&st, req.headers()) };
    let res = next.run(req).await;
    if let Some(user) = who {
        if res.status().is_success() {
            if let Some((what, server)) = events::describe(&method, &path) {
                events::audit(&st, &user, &what, &server, "");
            }
        }
    }
    res
}

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/setup", get(auth::setup_status).post(auth::setup))
        .route("/appearance", get(api::appearance))
        .route("/status", get(api::public_status))
        .route("/login", post(auth::login))
        .route("/register", post(register::register).layer(DefaultBodyLimit::max(16 * 1024)))
        .route("/logout", post(auth::logout))
        .route("/me", get(auth::me))
        .route("/me/password", post(auth::change_password))
        .route("/me/disclaimer", post(auth::accept_disclaimer))
        .route("/users", get(auth::list_users).post(auth::create_user))
        .route("/me/email", post(register::change_email))
        .route("/servers/{id}/idle", put(idle::set))
        .route("/plans", get(hosting::list_plans).post(hosting::add_plan))
        .route("/plans/{id}", put(hosting::change_plan).delete(hosting::remove_plan))
        .route("/me/plan", get(hosting::my_plan).post(hosting::ask_plan).delete(hosting::forget_ask))
        .route("/users/{id}/plan", post(hosting::answer))
        .route("/users/{id}/renew", post(hosting::renew_all))
        .route("/users/{id}/ban", post(hosting::ban).delete(hosting::unban))
        .route("/bans", get(hosting::bans))
        .route("/bans/remove", post(hosting::lift))
        .route("/users/waiting", axum::routing::delete(register::refuse_all))
        .route("/users/{id}/approve", post(register::approve))
        .route("/users/{id}", put(auth::update_user).delete(auth::delete_user))
        .route("/system", get(api::system))
        .route("/version", get(update::version))
        .route("/settings", get(api::get_settings).put(api::put_settings))
        .route("/https", get(api::get_https).post(api::put_https))
        .route("/me/2fa/start", post(auth::twofa_start))
        .route("/me/2fa/confirm", post(auth::twofa_confirm))
        .route("/me/2fa/off", post(auth::twofa_off))
        .route("/me/keys", get(auth::list_keys).post(auth::create_key))
        .route("/me/keys/{kid}", axum::routing::delete(auth::delete_key))
        .route("/permissions", get(auth::permissions))
        .route("/import", post(api::import_server))
        .route("/extensions", get(extensions::http::list))
        .route("/extensions/review", post(extensions::http::review).layer(DefaultBodyLimit::max(extensions::http::MAX_UPLOAD)))
        .route("/extensions/install", post(extensions::http::install))
        .route("/extensions/example", get(extensions::http::example))
        .route("/extensions/pages", get(extensions::http::pages))
        .route("/extensions/{id}", put(extensions::http::change).delete(extensions::http::remove))
        .route("/extensions/{id}/restart", post(extensions::http::restart))
        .route("/extensions/{id}/log", get(extensions::http::log))
        .route("/extensions/{id}/icon", get(extensions::http::icon))
        .route("/extensions/{id}/page", get(extensions::http::page))
        .route("/extensions/{id}/call", post(extensions::http::ask).layer(DefaultBodyLimit::max(256 * 1024)))
        .route("/networks", get(network::options).post(network::create))
        .route("/discord", get(discord::status).put(discord::save_token))
        .route("/servers/{id}/discord", put(discord::link).delete(discord::unlink))
        .route("/servers/{id}/discord/test", post(discord::test))
        .route("/store", get(gallery::list))
        .route("/store/install", post(gallery::install))
        .route("/store/repos", put(gallery::save_repos))
        .route("/games", get(games::list).post(games::write))
        .route("/games/upload", post(games::upload))
        .route("/games/{id}", get(games::open).delete(games::remove))
        .route("/games/{id}/export", get(games::export))
        .route("/games/{id}/icon", get(games::icon))
        .route("/types", put(api::save_types))
        .route("/branding/icon", post(api::upload_icon).delete(api::remove_icon))
        .route("/servers/{id}/game", get(games::settings).put(games::save_settings))
        .route("/servers/{id}/renew", post(limits::renew))
        .route("/limits/auto", get(limits::preview))
        .route("/servers/{id}/variables", get(bots::variables).put(bots::save_variables))
        .route("/servers/{id}/clone", post(api::clone_server))
        .route("/webhooks", get(api::list_webhooks).post(api::add_webhook))
        .route("/webhooks/{wid}", axum::routing::put(api::update_webhook).delete(api::delete_webhook))
        .route("/webhooks/{wid}/test", post(api::test_webhook))
        .route("/audit", get(api::audit_log))
        .route("/https/reset", post(api::reset_https))
        .route("/versions/{flavor}", get(api::versions))
        .route("/flavors", get(api::flavors))
        .route("/servers", get(api::list_servers).post(api::create_server))
        .route("/servers/{id}", get(api::get_server).put(api::update_server).delete(api::delete_server))
        .route("/servers/{id}/power", post(api::power))
        .route("/servers/{id}/metrics", get(api::metrics))
        .route("/servers/{id}/schedules", get(api::list_schedules).post(api::create_schedule))
        .route("/servers/{id}/schedules/{sid}", put(api::update_schedule).delete(api::delete_schedule))
        .route("/servers/{id}/schedules/{sid}/run", post(api::run_schedule))
        .route("/servers/{id}/command", post(api::command))
        .route("/servers/{id}/reinstall", post(api::reinstall))
        .route("/servers/{id}/beta-apis", get(api::beta_apis).post(api::enable_beta_apis))
        .route("/servers/{id}/waterdog/config", get(api::waterdog_config).put(api::save_waterdog_config))
        .route("/servers/{id}/waterdog", get(api::waterdog_settings).put(api::save_waterdog_settings))
        .route("/servers/{id}/install-upload", post(api::install_upload))
        .route("/servers/{id}/cancel", post(api::cancel_install))
        .route("/servers/{id}/console", get(api::console_ws))
        .route("/servers/{id}/players", get(api::known_players).post(api::player_action))
        .route("/servers/{id}/properties", get(api::get_properties).put(api::put_properties))
        .route("/servers/{id}/files", get(files::list))
        .route("/servers/{id}/files/content", get(files::read).put(files::write))
        .route("/servers/{id}/files/download", get(files::download))
        .route("/servers/{id}/files/upload", post(files::upload))
        .route("/servers/{id}/files/mkdir", post(files::mkdir))
        .route("/servers/{id}/files/rename", post(files::rename))
        .route("/servers/{id}/files/delete", post(files::delete))
        .route("/servers/{id}/backups", get(backups::list).post(backups::create))
        .route("/servers/{id}/backups/{name}", get(backups::download).delete(backups::delete))
        .route("/servers/{id}/backups/{name}/restore", post(backups::restore))
        .route("/servers/{id}/addons/sources", get(addons::sources))
        .route("/servers/{id}/addons/search", get(addons::search))
        .route("/servers/{id}/addons/install", post(addons::install))
        .route("/servers/{id}/addons/upload", post(addons::upload))
        .route("/servers/{id}/addons/installed", get(addons::installed))
        .route("/servers/{id}/addons/remove", post(addons::remove))
        .route("/servers/{id}/addons/icon/{uuid}", get(addons::icon))
        .layer(axum::middleware::from_fn_with_state(state.clone(), audit_layer));

    Router::new()
        .route("/", get(|| async {
            // Frames are for extensions' pages, and those can only show something from the panel itself.
            let rules = [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache"), (header::CONTENT_SECURITY_POLICY, "frame-src 'self'")];
            (rules, include_str!("../web/index.html")).into_response()
        }))
        .route("/app.js", asset!("app.js", "text/javascript; charset=utf-8"))
        .route("/pro.js", asset!("pro.js", "text/javascript; charset=utf-8"))
        .route("/hosting.js", asset!("hosting.js", "text/javascript; charset=utf-8"))
        .route("/style.css", asset!("style.css", "text/css; charset=utf-8"))
        .route("/logo.svg", asset!("logo.svg", "image/svg+xml"))
        .route("/brand", get(api::brand_icon))
        // A new name for the icon, so browsers drop the old cached tab icon.
        .route("/rusty-panel-pro-icon.svg", asset!("logo.svg", "image/svg+xml"))
        .route("/icon-192.png", png!("icon-192.png"))
        .route("/apple-touch-icon.png", png!("apple-touch-icon.png"))
        .route("/favicon.ico", png!("icon-192.png"))
        .nest("/api", api)
        .route("/healthz", get(|| async { "ok" }))
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024 * 1024))
        .with_state(state)
}

pub fn build_state(data_dir: PathBuf) -> store::anyhow_lite::Result<AppState> {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &std::path::Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m));
    let _ = std::fs::remove_dir_all(data_dir.join("tmp"));
    std::fs::create_dir_all(&data_dir)?;
    // Servers' users may pass through to their own folder, and see nothing else.
    mode(&data_dir, 0o711)?;
    for (sub, m) in [("servers", 0o711), ("games", 0o711), ("passwd", 0o711), ("backups", 0o700), ("tmp", 0o700), ("notes", 0o700), ("extensions", 0o700), ("branding", 0o700)] {
        std::fs::create_dir_all(data_dir.join(sub))?;
        mode(&data_dir.join(sub), m)?;
    }
    let store = store::Store::open(&data_dir.join("panel.json"))?;
    if store.read(|d| d.panel_id.is_empty()) {
        store.write(|d| d.panel_id = uuid::Uuid::new_v4().to_string()[..8].to_string())?;
    }
    docker::init(&data_dir, &store.read(|d| d.panel_id.clone()));
    let http = install::client();
    Ok(AppState(Arc::new(Inner {
        data_dir,
        store,
        sessions: auth::Sessions::default(),
        manager: runtime::Manager::default(),
        http,
        curseforge: curseforge::Cache::default(),
        metrics: Mutex::new(Default::default()),
        sys: Mutex::new(sysinfo::System::new()),
    })))
}

static APP: std::sync::OnceLock<Router> = std::sync::OnceLock::new();
static STATE: std::sync::OnceLock<AppState> = std::sync::OnceLock::new();

/// Every request goes to the panel once it's ready, and to the progress page before that.
async fn dispatch(req: axum::extract::Request) -> axum::response::Response {
    use tower::ServiceExt;
    let app = APP.get().cloned().unwrap_or_else(|| Router::new().fallback(|| async { (axum::http::StatusCode::SERVICE_UNAVAILABLE, "Rusty Panel Pro is starting. Try again in a moment.") }));
    match app.oneshot(req).await {
        Ok(r) => r,
        Err(e) => match e {},
    }
}

/// The panel's own port. CasaOS (80), Rusty Panel (8000) and Crafty (8443) use other ones.
pub const PORT: u16 = 8742;

fn main() -> std::process::ExitCode {
    // Each extension runs in a process of its own: this same program, started another way.
    match std::env::args().nth(1).as_deref() {
        Some(extensions::host::ARG) => extensions::host::run(),
        Some(extensions::host::PROBE_ARG) => extensions::host::probe(),
        _ => {
            if let Some(code) = cli::run(&std::env::args().skip(1).collect::<Vec<_>>()) {
                return code;
            }
            panel()
        }
    }
    std::process::ExitCode::SUCCESS
}

#[tokio::main]
async fn panel() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let data_dir = PathBuf::from(std::env::var("RPP_DATA").unwrap_or_else(|_| "./data".into()));
    let port: u16 = std::env::var("RPP_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT);
    // Open the port first, so the browser always gets an answer, even while the panel gets ready.
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr).await.expect("bind the panel port");
    let _ = std::fs::create_dir_all(&data_dir);
    let tls = if tls::wanted() {
        match tls::init(&data_dir) {
            Ok(t) => Some(t),
            Err(e) => {
                tracing::warn!("HTTPS is off because the certificate couldn't be loaded: {e}");
                None
            }
        }
    } else {
        None
    };
    let front = Router::new().fallback(dispatch);
    let shutdown = async {
        shutdown_signal().await;
        tracing::info!("The panel is stopping. Servers keep running.");
        if let Some(st) = STATE.get() {
            guard::save_seen(st);
        }
        // Open consoles would keep the panel waiting.
        tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            std::process::exit(0);
        });
    };
    let scheme = if tls.is_some() { "https" } else { "http" };
    let server = tokio::spawn(async move {
        match tls {
            Some(t) => tls::serve(listener, front, t, shutdown).await,
            None => axum::serve(listener, front.into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(shutdown).await.expect("panel server"),
        }
    });

    let state = match build_state(data_dir.clone()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Rusty Panel Pro couldn't open its data folder {}: {e}", data_dir.display());
            std::process::exit(1);
        }
    };
    let _ = STATE.set(state.clone());
    // Before anything touches a server's files.
    let st = state.clone();
    let _ = tokio::task::spawn_blocking(move || disks::start(&st)).await;
    limits::see_computer(&state).await;
    games::load(&state);
    let (crash_tx, crash_rx) = tokio::sync::mpsc::unbounded_channel();
    state.manager.set_crash_sender(crash_tx);
    // Servers that kept running while the panel was off are taken over before anything else starts.
    match docker::find_running().await {
        Ok(found) => {
            for (id, f) in found {
                match (state.server(&id), f) {
                    (Ok(cfg), docker::Found::Running(a, started, lines)) => state.manager.adopt(&cfg, a, started, lines).await,
                    (Ok(cfg), docker::Found::Ended(e)) => state.manager.get(&cfg).push(format!("[Panel] The server stopped while the panel was off{}.", e.code.map(|c| format!(" (exit code {c})")).unwrap_or_default())),
                    (Err(_), _) => docker::forget(&id).await,
                }
            }
        }
        Err(e) => tracing::warn!("Servers can't run yet: {e}"),
    }
    background::start(state.clone(), crash_rx);
    tokio::spawn(limits::keep_time(state.clone()));
    tokio::spawn(idle::watch(state.clone()));
    tokio::spawn(guard::write_down(state.clone()));
    tokio::spawn(docker::learn_addresses());
    tokio::spawn(ports::watch_other_apps());
    tokio::spawn(disks::watch(state.clone()));
    events::start(state.clone());
    discord::start(state.clone());
    extensions::start_all(&state);
    tokio::spawn(extensions::helpers::keep(state.clone()));

    // Start servers that are set to start with the panel, each after its own delay.
    for cfg in state.store.read(|d| d.servers.clone()).into_iter().filter(|s| s.auto_start) {
        let st = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(cfg.autostart_delay as u64)).await;
            if st.manager.get(&cfg).status() != runtime::Status::Stopped {
                return;
            }
            if let Err(e) = st.manager.start(&cfg).await {
                tracing::warn!("auto-start of {} failed: {e}", cfg.name);
            }
        });
    }
    let _ = APP.set(router(state));
    tracing::info!("Rusty Panel Pro {} is running on {scheme}://localhost:{port}", env!("CARGO_PKG_VERSION"));
    let _ = server.await;
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
}
