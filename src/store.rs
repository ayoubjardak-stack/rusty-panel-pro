//! Panel data (users, servers, settings) kept in one JSON file.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    #[default]
    User,
}

/// What a normal user may do on the servers they can open (admins can do everything).
pub const PERMISSIONS: &[(&str, &str)] = &[
    ("power", "Start, stop and restart"),
    ("commands", "Send console commands"),
    ("players", "Manage players"),
    ("files", "Use the file manager"),
    ("backups", "Make and restore backups"),
    ("schedule", "Change schedules"),
    ("config", "Change the config"),
    ("addons", "Install add-ons"),
    ("update", "Install and update server software"),
];

pub fn all_permissions() -> Vec<String> {
    PERMISSIONS.iter().map(|(p, _)| p.to_string()).collect()
}

/// A key that lets a script use the API as this user. Only a hash of it is kept.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ApiKey {
    pub id: String,
    pub name: String,
    /// The first characters, so the user can tell keys apart.
    pub prefix: String,
    pub hash: String,
    pub created: i64,
    #[serde(default)]
    pub last_used: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct User {
    /// The version of the first-time disclaimer this user accepted (0 = not yet).
    #[serde(default)]
    pub disclaimer: u32,
    pub id: String,
    pub username: String,
    /// As the user or an admin typed it. Nobody checked it, and only they see it.
    #[serde(default)]
    pub email: String,
    /// Made on the sign-in page, and no admin has said yes yet: they can't sign in.
    #[serde(default)]
    pub waiting: bool,
    pub password_hash: String,
    pub role: Role,
    /// Servers a normal user may manage (admins can manage all).
    #[serde(default)]
    pub servers: Vec<String>,
    pub created: i64,
    #[serde(default = "all_permissions")]
    pub permissions: Vec<String>,
    /// Two-factor sign-in secret (base32), when turned on.
    #[serde(default)]
    pub totp_secret: Option<String>,
    /// A secret being set up, until the first code is confirmed.
    #[serde(default)]
    pub totp_pending: Option<String>,
    /// Hashes of one-time recovery codes for two-factor sign-in.
    #[serde(default)]
    pub recovery_codes: Vec<String>,
    #[serde(default)]
    pub api_keys: Vec<ApiKey>,
    /// What this user may have at most. Empty uses the panel's normal limits. 0 means none.
    #[serde(default)]
    pub max_servers: Option<u32>,
    #[serde(default)]
    pub max_memory_mb: Option<u32>,
    /// 100 is one processor core.
    #[serde(default)]
    pub max_cpu: Option<u32>,
    /// Files and backups of all their servers together. 0 is no limit.
    #[serde(default)]
    pub max_disk_mb: Option<u32>,
    /// How often this user's servers must be renewed. Empty uses the panel's setting, 0 is never.
    #[serde(default)]
    pub renew_days: Option<u32>,

    // ---- As a customer of a hosting company ----
    /// The id of their plan. Empty follows the panel's normal limits. The numbers above win over it.
    #[serde(default)]
    pub plan: String,
    /// They asked for another plan, and no admin answered yet.
    #[serde(default)]
    pub plan_request: Option<PlanRequest>,
    /// The admins' own words about them, like an invoice number. The user never gets this.
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub ban: Option<Ban>,
    /// When they last had the panel open. Written now and then, see guard.rs.
    #[serde(default)]
    pub last_seen: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PlanRequest {
    pub plan: String,
    pub at: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Ban {
    /// The user reads this when they try to sign in.
    pub reason: String,
    pub at: i64,
    /// None is for good.
    pub until: Option<i64>,
    /// The admin who did it.
    pub by: String,
}

impl User {
    pub fn banned(&self, now: i64) -> bool {
        self.ban.as_ref().is_some_and(|b| b.until.is_none_or(|t| t > now))
    }
}

/// What a hosting company sells or gives: limits, a renewal time and a price.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Plan {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub about: String,
    /// In the company's own words, like "5 EUR a month". The panel takes no money.
    #[serde(default)]
    pub price: String,
    pub servers: u32,
    pub memory_mb: u32,
    pub cpu: u32,
    /// 0 is no limit.
    #[serde(default)]
    pub disk_mb: u32,
    /// Empty follows the panel's setting, 0 is never.
    #[serde(default)]
    pub renew_days: Option<u32>,
    /// Customers press Renew themselves. Otherwise only an admin renews, like after a payment.
    #[serde(default = "yes")]
    pub self_renew: bool,
    /// Minutes without players before a server stops. Empty follows the panel's setting, 0 is never.
    #[serde(default)]
    pub idle_minutes: Option<u32>,
    /// Customers can see it and ask for it.
    #[serde(default = "yes")]
    pub visible: bool,
}

/// An email address that can't be used for a new account, because its account was banned.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct BannedEmail {
    pub email: String,
    pub reason: String,
    pub at: i64,
    pub until: Option<i64>,
}

/// An internet address that can't sign in or make accounts for a while. Auto ban makes these.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Block {
    pub address: String,
    pub why: String,
    pub at: i64,
    pub until: i64,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Edition {
    Java,
    Bedrock,
    /// Not a Minecraft server: a bot or other program (see bots.rs). `flavor` is its language.
    Bot,
    /// Another game, from a game extension (see games.rs). `flavor` is the game's id.
    Game,
}

/// A setting given to a bot as an environment variable, like DISCORD_TOKEN.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EnvVar {
    pub name: String,
    #[serde(default)]
    pub value: String,
    /// Never sent to the browser again, and hidden in the console.
    #[serde(default)]
    pub secret: bool,
}

/// The Discord channel a server is linked to, and what goes through.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DiscordLink {
    pub channel_id: String,
    /// Shown in the panel, like "My Discord #survival".
    #[serde(default)]
    pub channel_name: String,
    #[serde(default = "yes")]
    pub chat_to_discord: bool,
    #[serde(default = "yes")]
    pub chat_to_game: bool,
    #[serde(default = "yes")]
    pub joins: bool,
    #[serde(default = "yes")]
    pub status: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ServerConfig {
    pub id: String,
    pub name: String,
    pub edition: Edition,
    /// vanilla | paper | custom | bedrock
    pub flavor: String,
    pub version: String,
    pub port: u16,
    /// The most memory the server's container can use, everything included.
    pub memory_mb: u32,
    /// The most processor it can use. 100 is one core, 0 is no limit.
    #[serde(default)]
    pub cpu: u32,
    /// The most disk its files and backups can take together. 0 is no limit. See disks.rs.
    #[serde(default)]
    pub disk_mb: u32,
    /// The user it belongs to. Empty means the panel's admins; those have no limits or renewals.
    #[serde(default)]
    pub owner: String,
    /// Its own Linux user.
    #[serde(default)]
    pub uid: u32,
    /// When it stops unless its owner renews it.
    #[serde(default)]
    pub expires_at: Option<i64>,
    /// This server's own minutes without players before it stops. Empty follows the panel or the
    /// owner's plan, 0 is never.
    #[serde(default)]
    pub idle_minutes: Option<u32>,
    /// The end time that the owner was last warned about.
    #[serde(default)]
    pub warned_for: i64,
    /// Games: the ports besides the main one, by their id in the game's extension.
    #[serde(default)]
    pub ports: BTreeMap<String, u16>,
    /// More ports to open, for plugins like web maps and voice chat.
    #[serde(default)]
    pub more_ports: Vec<u16>,
    /// Proxies: the number of the network shared with the servers behind it. 0 when there's none yet.
    #[serde(default)]
    pub net: u8,
    /// Proxies: which address each server has on that network.
    #[serde(default)]
    pub net_addresses: BTreeMap<String, u8>,
    #[serde(default)]
    pub java_args: String,
    #[serde(default)]
    pub auto_start: bool,
    pub created: i64,
    /// Command that starts the server. Empty means Rusty Panel Pro picks it for the server type.
    #[serde(default)]
    pub exec_command: String,
    /// Typed into the console to stop the server.
    #[serde(default = "default_stop")]
    pub stop_command: String,
    /// Seconds to wait before starting with the panel.
    #[serde(default)]
    pub autostart_delay: u32,
    /// Seconds to wait after the stop command before the process is killed.
    #[serde(default = "default_timeout")]
    pub shutdown_timeout: u32,
    /// Exit codes that count as a normal stop, comma separated.
    #[serde(default = "default_ignored")]
    pub ignored_exit_codes: String,
    /// Delete files in logs/ older than this many days. 0 keeps them.
    #[serde(default)]
    pub log_days: u32,
    /// Restart the server when it crashes.
    #[serde(default = "yes")]
    pub crash_detection: bool,
    /// Count this server's players in the dashboard total.
    #[serde(default = "yes")]
    pub count_players: bool,
    /// Show this server on the public status page.
    #[serde(default)]
    pub show_on_status: bool,
    #[serde(default)]
    pub schedules: Vec<Schedule>,
    /// "auto" (pick by Minecraft version), or a major version like "21".
    #[serde(default = "default_java")]
    pub java_version: String,
    /// Folders, files or "*.ext" left out of backups.
    #[serde(default)]
    pub backup_exclude: Vec<String>,
    /// Compress backups (smaller, slower). Off stores files as they are.
    #[serde(default = "yes")]
    pub backup_compress: bool,
    /// Make a backup before installing or updating the server software.
    #[serde(default = "yes")]
    pub backup_before_update: bool,
    /// Bedrock: the address players use to reach this PC, for server-public-ip. Empty leaves it out.
    #[serde(default)]
    pub public_ip: String,
    /// A second port for Bedrock players on Java servers that take both (crossplay with Geyser, Pumpkin). 0 means none.
    #[serde(default)]
    pub bedrock_port: u16,
    /// Bedrock: Beta APIs turned on for the world. It can only be turned on.
    #[serde(default)]
    pub beta_apis: bool,
    /// WaterdogPE: the Bedrock servers behind this proxy, by id. Players join the first one.
    #[serde(default)]
    pub proxy_servers: Vec<String>,
    /// WaterdogPE: everyone may use /server to switch servers.
    #[serde(default = "yes")]
    pub proxy_everyone_server: bool,
    /// Players who may use /server on the proxy even when not everyone may.
    #[serde(default)]
    pub proxy_server_players: Vec<String>,
    /// Bots: the file that is started. Empty means Rusty Panel Pro looks for it.
    #[serde(default)]
    pub bot_main: String,
    /// Bots: environment variables, kept here and not in the bot's folder, so backups don't hold them.
    #[serde(default)]
    pub bot_env: Vec<EnvVar>,
    /// Bots: a hash of the library list that was last installed.
    #[serde(default)]
    pub bot_stamp: String,
    #[serde(default)]
    pub discord: Option<DiscordLink>,
}

fn default_java() -> String {
    "auto".into()
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Schedule {
    pub id: String,
    pub name: String,
    /// start | stop | restart | command | backup
    pub action: String,
    #[serde(default)]
    pub command: String,
    pub every: u32,
    /// minutes | hours | days
    pub unit: String,
    pub enabled: bool,
    /// Unix time of the next run.
    pub next_run: i64,
    #[serde(default)]
    pub last_run: Option<i64>,
    /// Runs one time only, then turns itself off.
    #[serde(default)]
    pub once: bool,
    /// Tell players in chat 30 seconds before a restart or stop.
    #[serde(default)]
    pub warn: bool,
}

impl Schedule {
    pub fn interval_secs(&self) -> i64 {
        let mult = match self.unit.as_str() {
            "minutes" => 60,
            "days" => 86400,
            _ => 3600,
        };
        self.every.max(1) as i64 * mult
    }
}

fn default_stop() -> String {
    "stop".into()
}
fn default_timeout() -> u32 {
    60
}
fn default_ignored() -> String {
    "0".into()
}
fn yes() -> bool {
    true
}

impl ServerConfig {
    pub fn new(name: String, edition: Edition, flavor: String, version: String, port: u16, memory_mb: u32) -> Self {
        ServerConfig {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            edition,
            flavor,
            version,
            port,
            memory_mb,
            cpu: 0,
            disk_mb: 0,
            owner: String::new(),
            uid: 0,
            expires_at: None,
            idle_minutes: None,
            warned_for: 0,
            ports: BTreeMap::new(),
            more_ports: Vec::new(),
            net: 0,
            net_addresses: BTreeMap::new(),
            java_args: String::new(),
            auto_start: false,
            created: chrono::Utc::now().timestamp(),
            exec_command: String::new(),
            stop_command: default_stop(),
            autostart_delay: 0,
            shutdown_timeout: default_timeout(),
            ignored_exit_codes: default_ignored(),
            log_days: 0,
            crash_detection: true,
            count_players: true,
            show_on_status: false,
            schedules: vec![],
            java_version: default_java(),
            backup_exclude: Vec::new(),
            backup_compress: true,
            backup_before_update: true,
            public_ip: String::new(),
            bedrock_port: 0,
            beta_apis: false,
            proxy_servers: Vec::new(),
            proxy_everyone_server: true,
            proxy_server_players: Vec::new(),
            bot_main: String::new(),
            bot_env: Vec::new(),
            bot_stamp: String::new(),
            discord: None,
        }
    }

    pub fn ignored_codes(&self) -> Vec<i32> {
        self.ignored_exit_codes.split(',').filter_map(|c| c.trim().parse().ok()).collect()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CatalogEntry {
    pub name: String,
    pub description: String,
    /// GitHub "owner/repo"; the newest release's .mcaddon/.mcpack is installed.
    pub repo: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Settings {
    #[serde(default = "default_catalog")]
    pub bedrock_catalog: Vec<CatalogEntry>,
    /// Key for api.curseforge.com, from console.curseforge.com. Never sent to the browser.
    #[serde(default)]
    pub curseforge_api_key: String,
    /// Used for CurseForge when no key is set. Empty turns CurseForge off without a key.
    #[serde(default = "default_cf_proxy")]
    pub curseforge_proxy: String,
    #[serde(default = "default_panel_name")]
    pub panel_name: String,
    /// One of api::THEMES
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Accent colour as #rrggbb
    #[serde(default = "default_accent")]
    pub accent: String,
    /// Memory given to new Java servers
    #[serde(default = "default_memory")]
    pub default_memory_mb: u32,
    /// How many backups to keep per server; older ones are deleted. 0 keeps all.
    #[serde(default)]
    pub max_backups: u32,
    #[serde(default)]
    pub webhooks: Vec<Webhook>,
    /// Token of the owner's own Discord bot, for linking servers. Never sent to the browser.
    #[serde(default)]
    pub discord_token: String,

    // ---- What users get ----
    /// Users can make servers themselves, inside their limits.
    #[serde(default = "yes")]
    pub user_create: bool,
    #[serde(default = "default_max_servers")]
    pub max_servers: u32,
    #[serde(default = "default_max_memory")]
    pub max_memory_mb: u32,
    #[serde(default = "default_max_cpu")]
    pub max_cpu: u32,
    /// 0 is no limit, which is also what a panel from before there were disk limits keeps.
    #[serde(default)]
    pub max_disk_mb: u32,
    /// The panel picks the limits above from what the computer has.
    #[serde(default)]
    pub limits_auto: bool,
    /// With `limits_auto`: how many users share the computer.
    #[serde(default = "default_auto_users")]
    pub auto_users: u32,
    /// What the computer was like when the limits were picked. They only change when it does.
    #[serde(default)]
    pub auto_for: String,
    /// Users' servers stop after this many days unless they press Renew. 0 turns this off.
    #[serde(default = "default_renew")]
    pub renew_days: u32,
    /// The days go by the server's size instead: small, middle and big ones. 0 is never.
    #[serde(default)]
    pub renew_auto: bool,
    #[serde(default = "default_renew_sizes")]
    pub renew_sizes: [u32; 3],
    /// What happens to a server that wasn't renewed: "keep" (stop it, keep its files) or "delete".
    #[serde(default = "default_expired")]
    pub expired_action: String,
    /// With "delete": this many days after it stopped.
    #[serde(default = "default_delete_after")]
    pub delete_after_days: u32,
    /// When "delete" was turned on. Servers that had stopped before get the full time from then.
    #[serde(default)]
    pub delete_since: i64,
    /// Ports that users' servers can use.
    #[serde(default = "default_ports")]
    pub user_ports: (u16, u16),

    // ---- The company that runs the panel ----
    /// On the sign-in page and under every page. Empty shows nothing.
    #[serde(default)]
    pub company_name: String,
    /// Where users ask for help: an email address, a web address, a phone number or words.
    #[serde(default)]
    pub support_contact: String,
    /// Everybody needs two-factor sign-in before they can do anything else.
    #[serde(default)]
    pub require_2fa: bool,
    /// Only addresses at these domains. Empty leaves it to `register_gmail_only`.
    #[serde(default)]
    pub email_domains: Vec<String>,

    // ---- Hosting ----
    /// The plan of new accounts. Empty gives them the panel's normal limits.
    #[serde(default)]
    pub default_plan: String,
    /// Customers' servers stop after this many minutes without players. 0 is never.
    #[serde(default)]
    pub idle_minutes: u32,
    /// Admins' own servers stop after that time too.
    #[serde(default)]
    pub idle_admins: bool,
    /// Block an internet address for a while after too many wrong passwords or new accounts.
    #[serde(default)]
    pub auto_ban: bool,
    #[serde(default = "default_ban_tries")]
    pub auto_ban_tries: u32,
    #[serde(default = "default_ban_minutes")]
    pub auto_ban_minutes: u32,
    /// Tell the admins about a customer's server that works at full power this many hours with
    /// nobody on it. 0 is never.
    #[serde(default)]
    pub busy_hours: u32,

    // ---- New accounts ----
    /// People can create an account on the sign-in page.
    #[serde(default)]
    pub register_on: bool,
    /// Those accounts wait until an admin says yes.
    #[serde(default = "yes")]
    pub register_approve: bool,
    #[serde(default = "yes")]
    pub register_gmail_only: bool,
    /// No new accounts once the panel has this many users.
    #[serde(default = "default_register_max")]
    pub register_max: u32,

    // ---- What can be made ----
    #[serde(default = "yes")]
    pub bots_enabled: bool,
    /// GitHub repos to read extensions from, besides Rusty Panel Pro's own.
    #[serde(default)]
    pub stores: Vec<String>,
    /// Server types the owner took away, by id.
    #[serde(default)]
    pub hidden_types: Vec<String>,

    // ---- Look ----
    /// "round", "soft" or "square"
    #[serde(default = "default_corners")]
    pub corners: String,
    /// Shown at the top of every page.
    #[serde(default)]
    pub announcement: String,
    /// Shown on the sign-in page.
    #[serde(default)]
    pub login_message: String,
    /// Shown at the bottom, before the link to Rusty Panel's site.
    #[serde(default)]
    pub footer_text: String,
    #[serde(default)]
    pub custom_css: String,
    /// The file type of the panel's own icon in data/branding, or empty for the normal one.
    #[serde(default)]
    pub icon: String,
    /// Changes with the icon, so browsers load the new one.
    #[serde(default)]
    pub icon_stamp: i64,
}

/// Sends server events to Discord or any address that takes JSON.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Webhook {
    pub id: String,
    pub name: String,
    pub url: String,
    /// "discord" or "json"
    pub kind: String,
    /// Event kinds, see events::KINDS
    pub events: Vec<String>,
    /// Server ids; empty means every server.
    #[serde(default)]
    pub servers: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

pub fn default_cf_proxy() -> String {
    "https://cfproxy.fly.dev".into()
}

fn default_max_servers() -> u32 {
    2
}
fn default_max_memory() -> u32 {
    4096
}
fn default_max_cpu() -> u32 {
    200
}
fn default_ban_tries() -> u32 {
    10
}
fn default_ban_minutes() -> u32 {
    30
}
fn default_register_max() -> u32 {
    50
}
fn default_auto_users() -> u32 {
    4
}
fn default_renew_sizes() -> [u32; 3] {
    [7, 3, 1]
}
fn default_renew() -> u32 {
    3
}
fn default_expired() -> String {
    "keep".into()
}
fn default_delete_after() -> u32 {
    3
}
fn default_ports() -> (u16, u16) {
    (26000, 29999)
}
fn default_corners() -> String {
    "round".into()
}
fn default_panel_name() -> String {
    "Rusty Panel Pro".into()
}
fn default_theme() -> String {
    "midnight".into()
}
fn default_accent() -> String {
    "#f0803c".into()
}
fn default_memory() -> u32 {
    2048
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            bedrock_catalog: default_catalog(),
            curseforge_api_key: String::new(),
            curseforge_proxy: default_cf_proxy(),
            panel_name: default_panel_name(),
            theme: default_theme(),
            accent: default_accent(),
            default_memory_mb: default_memory(),
            max_backups: 0,
            webhooks: Vec::new(),
            discord_token: String::new(),
            user_create: true,
            max_servers: default_max_servers(),
            max_memory_mb: default_max_memory(),
            max_cpu: default_max_cpu(),
            max_disk_mb: 20 * 1024,
            limits_auto: false,
            auto_users: default_auto_users(),
            auto_for: String::new(),
            renew_days: default_renew(),
            renew_auto: false,
            renew_sizes: default_renew_sizes(),
            expired_action: default_expired(),
            delete_after_days: default_delete_after(),
            delete_since: 0,
            user_ports: default_ports(),
            company_name: String::new(),
            support_contact: String::new(),
            require_2fa: false,
            email_domains: Vec::new(),
            default_plan: String::new(),
            idle_minutes: 0,
            idle_admins: false,
            auto_ban: false,
            auto_ban_tries: default_ban_tries(),
            auto_ban_minutes: default_ban_minutes(),
            busy_hours: 0,
            register_on: false,
            register_approve: true,
            register_gmail_only: true,
            register_max: default_register_max(),
            bots_enabled: true,
            stores: Vec::new(),
            hidden_types: Vec::new(),
            corners: default_corners(),
            announcement: String::new(),
            login_message: String::new(),
            footer_text: String::new(),
            custom_css: String::new(),
            icon: String::new(),
            icon_stamp: 0,
        }
    }
}

/// The catalog starts empty: add your own GitHub repos in Panel settings.
pub fn default_catalog() -> Vec<CatalogEntry> {
    Vec::new()
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Data {
    #[serde(default)]
    pub users: Vec<User>,
    #[serde(default)]
    pub servers: Vec<ServerConfig>,
    #[serde(default)]
    pub plans: Vec<Plan>,
    #[serde(default)]
    pub banned_emails: Vec<BannedEmail>,
    #[serde(default)]
    pub blocks: Vec<Block>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub extensions: Vec<ExtensionState>,
    /// This panel's own short name, for telling its containers from another panel's.
    #[serde(default)]
    pub panel_id: String,
    /// The next server's Linux user, counted from FIRST_UID. Never used twice, so a deleted
    /// server's leftovers can't end up in a new server's hands.
    #[serde(default)]
    pub next_user: u32,
    /// What this computer has, for Auto limits and Auto renewal.
    #[serde(default)]
    pub computer: Computer,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, Debug, PartialEq)]
pub struct Computer {
    pub memory_mb: u64,
    pub cpus: u32,
    pub disk_mb: u64,
    /// What servers could take of the disk: what's free, and what they have already.
    pub disk_room_mb: u64,
}

/// Linux users for servers start here: above the ranges that Linux systems hand out themselves.
pub const FIRST_UID: u32 = 1_900_000_000;

impl Data {
    pub fn plan(&self, id: &str) -> Option<&Plan> {
        self.plans.iter().find(|p| p.id == id)
    }
    /// A Linux user nobody had before. 0 when the panel isn't root.
    pub fn new_uid(&mut self) -> u32 {
        self.next_user += 1;
        if crate::jail::is_root() { FIRST_UID + self.next_user } else { 0 }
    }

    pub fn user(&self, id: &str) -> Option<&User> {
        self.users.iter().find(|u| u.id == id)
    }
}

/// An installed extension: what the owner decided about it. Its files are in data/extensions/<id>.
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct ExtensionState {
    pub id: String,
    pub enabled: bool,
    /// Permissions the owner allowed, see extensions::package::PERMISSIONS.
    #[serde(default)]
    pub granted: Vec<String>,
    /// Websites the owner allowed.
    #[serde(default)]
    pub hosts: Vec<String>,
    /// The image of the helper program the owner allowed. Empty for none.
    #[serde(default)]
    pub helper_image: String,
    /// Every server, also ones made later. Otherwise only `servers`.
    #[serde(default)]
    pub all_servers: bool,
    #[serde(default)]
    pub servers: Vec<String>,
    /// The extension's own settings, as the owner filled them in.
    #[serde(default)]
    pub settings: serde_json::Map<String, serde_json::Value>,
    /// Normal users can open its page too, not only admins.
    #[serde(default)]
    pub open_to_users: bool,
    pub installed: i64,
    /// Why Rusty Panel Pro turned it off, if it did.
    #[serde(default)]
    pub error: String,
}

pub struct Store {
    path: PathBuf,
    /// One save at a time, so an older state never lands on top of a newer one.
    saving: std::sync::Mutex<()>,
    data: RwLock<Data>,
}

impl Store {
    pub fn open(path: &Path) -> anyhow_lite::Result<Store> {
        let data = if path.exists() {
            let text = std::fs::read_to_string(path)?;
            serde_json::from_str(&text)?
        } else {
            Data::default()
        };
        let store = Store { path: path.to_path_buf(), saving: Default::default(), data: RwLock::new(data) };
        store.save()?;
        Ok(store)
    }

    pub fn read<T>(&self, f: impl FnOnce(&Data) -> T) -> T {
        f(&self.data.read().unwrap())
    }

    /// Change the data and save it to disk.
    pub fn write<T>(&self, f: impl FnOnce(&mut Data) -> T) -> anyhow_lite::Result<T> {
        let out = {
            let mut d = self.data.write().unwrap();
            f(&mut d)
        };
        self.save()?;
        Ok(out)
    }

    fn save(&self) -> anyhow_lite::Result<()> {
        let _one = self.saving.lock().unwrap();
        let text = {
            let d = self.data.read().unwrap();
            serde_json::to_string_pretty(&*d)?
        };
        let tmp = self.path.with_extension("json.tmp");
        // It holds password hashes, keys and bot tokens, so only the panel's own user may read it.
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let _ = std::fs::remove_file(&tmp);
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

/// A tiny boxed-error alias so the crate needs no extra error library.
pub mod anyhow_lite {
    pub type Error = Box<dyn std::error::Error + Send + Sync>;
    pub type Result<T> = std::result::Result<T, Error>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("panel.json");
        let s = Store::open(&p).unwrap();
        s.write(|d| {
            d.users.push(User {
                disclaimer: 0,
                id: "u1".into(),
                username: "ayub".into(),
                password_hash: "x".into(),
                role: Role::Admin,
                servers: vec![],
                created: 0,
                permissions: all_permissions(),
                ..Default::default()
            })
        })
        .unwrap();
        let s2 = Store::open(&p).unwrap();
        assert_eq!(s2.read(|d| d.users[0].username.clone()), "ayub");
        assert_eq!(s2.read(|d| d.settings.bedrock_catalog.len()), 0);
    }
}
