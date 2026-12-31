//! Picks the Java each server needs. Java comes as an image (Eclipse Temurin), so nothing is
//! installed on the computer itself.

use crate::store::ServerConfig;

/// Java versions that can be picked in Config.
pub const CHOICES: &[u32] = &[8, 11, 17, 21, 25];
/// For servers that don't say what they need, and for proxies: current ones need the newest.
const NEWEST: u32 = 25;

/// The Java a Minecraft version needs: 26.1+ needs 25, 1.20.5+ needs 21, 1.18+ needs 17, older needs 8.
pub fn needed_for_minecraft(version: &str) -> Option<u32> {
    let parts: Vec<u32> = version.split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect();
    let major = *parts.first()?;
    if major >= 26 {
        return Some(25);
    }
    if major != 1 {
        return None;
    }
    let minor = parts.get(1).copied().unwrap_or(0);
    let patch = parts.get(2).copied().unwrap_or(0);
    Some(if minor >= 21 || (minor == 20 && patch >= 5) {
        21
    } else if minor >= 17 {
        17
    } else {
        8
    })
}

/// What "auto" picks for this server.
pub fn auto(cfg: &ServerConfig) -> u32 {
    match cfg.flavor.as_str() {
        "waterdogpe" | "velocity" | "jar" => NEWEST,
        _ => needed_for_minecraft(&cfg.version).unwrap_or(NEWEST),
    }
}

/// The Java version this server uses.
pub fn wanted(cfg: &ServerConfig) -> u32 {
    cfg.java_version.parse().ok().filter(|v| CHOICES.contains(v)).unwrap_or_else(|| auto(cfg))
}

pub fn image_for(major: u32) -> String {
    std::env::var("RPP_JAVA_IMAGE").unwrap_or_else(|_| "eclipse-temurin:{version}-jre".into()).replace("{version}", &major.to_string())
}

pub fn image(cfg: &ServerConfig) -> String {
    image_for(wanted(cfg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Edition;

    #[test]
    fn java_for_each_server() {
        for (v, j) in [("26.3", Some(25)), ("1.21.4", Some(21)), ("1.20.5", Some(21)), ("1.20.4", Some(17)), ("1.18", Some(17)), ("1.16.5", Some(8)), ("latest", None)] {
            assert_eq!(needed_for_minecraft(v), j, "{v}");
        }
        let mut c = ServerConfig::new("s".into(), Edition::Java, "paper".into(), "1.20.4".into(), 25565, 2048);
        assert_eq!(image(&c), "eclipse-temurin:17-jre");
        c.java_version = "21".into();
        assert_eq!(wanted(&c), 21);
        c.java_version = "auto".into();
        c.flavor = "velocity".into();
        assert_eq!(wanted(&c), 25);
    }
}
