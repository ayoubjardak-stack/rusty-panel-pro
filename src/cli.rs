//! What `sudo rusty-panel-pro <word>` does in a terminal. Without a word it's the panel itself.

use crate::store::Store;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

const SETTINGS: &str = "/etc/rusty-panel-pro.env";
const SERVICE: &str = "rusty-panel-pro";
const INSTALLER: &str = "https://raw.githubusercontent.com/ayoubjardak-stack/rusty-panel-pro/main/install.sh";

const HELP: &str = "Rusty Panel Pro (beta)

  sudo rusty-panel-pro status                  Is the panel running, and at which address
  sudo rusty-panel-pro reset-password NAME     Give a user a new password, and turn off their two-factor sign-in
  sudo rusty-panel-pro reset-look              Take away your own CSS, icon and theme
  sudo rusty-panel-pro update                  Get the newest version. Your servers keep running
  sudo rusty-panel-pro uninstall               Take the panel off this computer. It asks about your data
  rusty-panel-pro version                      Show the version

Website: https://rustypanel.vercel.app/
";

/// Run the word that was typed. None: there was no word, so this is the panel.
pub fn run(args: &[String]) -> Option<ExitCode> {
    let word = args.first()?;
    let done = match word.as_str() {
        "version" | "--version" | "-V" => {
            println!("Rusty Panel Pro {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "status" => status(),
        "reset-password" => reset_password(args.get(1).map(String::as_str)),
        "reset-look" => reset_look(),
        "update" => installer(&[]),
        "uninstall" => installer(&["--uninstall"]),
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(())
        }
        _ => {
            eprint!("{HELP}");
            return Some(ExitCode::from(2));
        }
    };
    Some(match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    })
}

/// A setting of the installed panel: from this terminal, or else from its settings file.
fn setting(name: &str) -> Option<String> {
    std::env::var(name).ok().or_else(|| std::fs::read_to_string(SETTINGS).ok()?.lines().find_map(|l| l.trim().strip_prefix(name)?.strip_prefix('=').map(|v| v.trim().trim_matches('"').to_string())))
}

fn data_file() -> Result<PathBuf, String> {
    let f = PathBuf::from(setting("RPP_DATA").unwrap_or_else(|| "/var/lib/rusty-panel-pro".into())).join("panel.json");
    match std::fs::File::open(&f) {
        Ok(_) => Ok(f),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Err("Type sudo in front of it.".into()),
        Err(_) => Err(format!("There's no panel here yet ({} isn't there).", f.display())),
    }
}

fn systemctl(what: &str) -> bool {
    Command::new("systemctl").args([what, SERVICE]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

fn status() -> Result<(), String> {
    let port = setting("RPP_PORT").unwrap_or_else(|| crate::PORT.to_string());
    let scheme = if setting("RPP_HTTPS").is_some_and(|v| matches!(v.as_str(), "0" | "off" | "false" | "no")) { "http" } else { "https" };
    println!("Rusty Panel Pro {}", env!("CARGO_PKG_VERSION"));
    println!("Panel:   {}", if systemctl("is-active") { "running" } else { "not running. Start it with: sudo systemctl start rusty-panel-pro" });
    println!("Address: {scheme}://this computer's address:{port}");
    println!("Log:     sudo journalctl -u rusty-panel-pro");
    Ok(())
}

/// Change the panel's data while the panel isn't running, so it can't write over the change.
fn change(f: impl FnOnce(&mut crate::store::Data) -> Result<(), String>) -> Result<(), String> {
    let file = data_file()?;
    let was_on = systemctl("is-active");
    if was_on && !systemctl("stop") {
        return Err("The panel couldn't be stopped. Type sudo in front of it.".into());
    }
    let done = Store::open(&file).map_err(|e| e.to_string()).and_then(|s| s.write(f).map_err(|e| e.to_string())?);
    if was_on && !systemctl("start") {
        return Err("The panel didn't start again. See: sudo journalctl -u rusty-panel-pro".into());
    }
    done
}

fn reset_password(name: Option<&str>) -> Result<(), String> {
    let name = name.ok_or("Write the user's name behind it, like: sudo rusty-panel-pro reset-password sam")?;
    let users = Store::open(&data_file()?).map_err(|e| e.to_string())?.read(|d| d.users.iter().map(|u| u.username.clone()).collect::<Vec<_>>());
    if !users.iter().any(|u| u.eq_ignore_ascii_case(name)) {
        return Err(format!("There's no user {name}. The users are: {}", users.join(", ")));
    }
    // A password nobody has to think of, that's easy to type once.
    let new = crate::games::random_password();
    let hash = crate::auth::hash_password(&new).map_err(|e| e.message)?;
    change(|d| {
        let u = d.users.iter_mut().find(|u| u.username.eq_ignore_ascii_case(name)).ok_or("The user is gone")?;
        u.password_hash = hash;
        u.totp_secret = None;
        u.totp_pending = None;
        u.recovery_codes.clear();
        // Whoever is root on this computer is its owner, also when another admin banned them.
        if u.role == crate::store::Role::Admin {
            u.ban = None;
        }
        Ok(())
    })?;
    println!("The new password of {name} is: {new}\nSign in with it, then change it in My account.");
    let _ = std::io::stdout().flush();
    Ok(())
}

fn reset_look() -> Result<(), String> {
    change(|d| {
        let normal = crate::store::Settings::default();
        let s = &mut d.settings;
        s.theme = normal.theme;
        s.accent = normal.accent;
        s.corners = normal.corners;
        s.custom_css.clear();
        s.icon.clear();
        Ok(())
    })?;
    println!("The panel has its normal look again.");
    Ok(())
}

/// The installer does the updating and the removing too, always in its newest version.
fn installer(args: &[&str]) -> Result<(), String> {
    if !crate::jail::is_root() {
        return Err("Type sudo in front of it.".into());
    }
    let got = Command::new("curl").args(["-fsSL", "--proto", "=https", INSTALLER]).output().map_err(|_| "This needs curl. Install it first.")?;
    // Taking it off also works without the internet, with the copy the installer left here.
    let script = if got.status.success() { got.stdout } else { std::fs::read("/usr/local/share/rusty-panel-pro/install.sh").ok().filter(|_| !args.is_empty()).ok_or("The installer couldn't be downloaded from GitHub. Try again later.")? };
    let ok = Command::new("bash").arg("-c").arg(String::from_utf8_lossy(&script).as_ref()).arg("install.sh").args(args).status().map(|s| s.success()).unwrap_or(false);
    if ok { Ok(()) } else { Err("The installer stopped. The lines above say why.".into()) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_word_is_never_the_panel() {
        let run = |a: &[&str]| super::run(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(run(&[]).is_none());
        assert!(run(&["version"]).is_some());
        assert!(run(&["nonsense"]).is_some());
    }
}
