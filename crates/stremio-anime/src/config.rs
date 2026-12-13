use data_encoding::BASE64URL_NOPAD;
use debrid::{Provider, SubmitPolicy};
use std::{
    env, fs,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    num::NonZeroU16,
};
use url::{Host, Url};

pub(crate) struct Config {
    pub(crate) listen: SocketAddr,
    pub(crate) base: Url,
    pub(crate) key: String,
    pub(crate) policy: SubmitPolicy,
}

impl Config {
    pub(crate) fn load() -> Result<Self, String> {
        let bind = variable("STREMIO_ANIME_BIND")?
            .as_deref()
            .unwrap_or("127.0.0.1")
            .parse::<IpAddr>()
            .map_err(|_| "STREMIO_ANIME_BIND must be an IP address")?;
        let port = variable("STREMIO_ANIME_PORT")?
            .as_deref()
            .unwrap_or("7010")
            .parse::<NonZeroU16>()
            .map_err(|_| "STREMIO_ANIME_PORT must be between 1 and 65535")?;
        let listen = SocketAddr::new(bind, port.get());
        // A wildcard listener is never a client destination.
        let origin = variable("STREMIO_ANIME_BASE_URL")?
            .unwrap_or_else(|| format!("http://127.0.0.1:{port}"));
        let base = parse_base(&origin).ok_or(
            "STREMIO_ANIME_BASE_URL must be an HTTPS origin or http://127.0.0.1 with an optional port",
        )?;
        let key = secret("STREMIO_ANIME_KEY")?;
        if key.len() != 32 || BASE64URL_NOPAD.decode(key.as_bytes()).is_err() {
            return Err("expected a 32-character base64url installation key".into());
        }
        let policy = match variable("STREMIO_ANIME_DOWNLOAD_POLICY")?.as_deref() {
            None | Some("allow") => SubmitPolicy::AllowDownload,
            Some("cached-only") => SubmitPolicy::CachedOnly,
            _ => return Err("set STREMIO_ANIME_DOWNLOAD_POLICY to allow or cached-only".into()),
        };
        Ok(Self {
            listen,
            base,
            key,
            policy,
        })
    }

    pub(crate) fn manifest(&self) -> String {
        format!("{}a/{}/manifest.json", self.base, self.key)
    }
}

fn parse_base(value: &str) -> Option<Url> {
    // Reject paths and credentials before URL normalization can remove them.
    let (_, authority) = value.strip_suffix('/').unwrap_or(value).split_once("://")?;
    if authority.contains(['/', '\\', '@', '*', '%', '?', '#'])
        || authority.ends_with(':')
        || value.contains(char::is_whitespace)
        || value.contains(char::is_control)
    {
        return None;
    }
    let url = Url::parse(value).ok()?;
    if url.port() == Some(0) {
        return None;
    }
    match (url.scheme(), url.host()?) {
        ("http", Host::Ipv4(Ipv4Addr::LOCALHOST)) => Some(url),
        ("https", Host::Ipv4(ip)) if ip.is_unspecified() => None,
        ("https", Host::Ipv6(ip)) if ip.is_unspecified() => None,
        ("https", _) => Some(url),
        _ => None,
    }
}

pub(crate) fn account() -> Result<(Provider, String), String> {
    match variable("STREMIO_ANIME_PROVIDER")?.as_deref() {
        Some("torbox") => Ok((Provider::TorBox, secret("TORBOX_TOKEN")?)),
        Some("realdebrid") => Ok((Provider::RealDebrid, secret("REALDEBRID_TOKEN")?)),
        _ => Err("set STREMIO_ANIME_PROVIDER to torbox or realdebrid".into()),
    }
}

fn variable(name: &str) -> Result<Option<String>, String> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(format!("{name} must be UTF-8")),
    }
}

fn secret(name: &str) -> Result<String, String> {
    let file = format!("{name}_FILE");
    match (variable(name)?, env::var_os(&file)) {
        (Some(value), None) => Ok(value),
        (None, Some(path)) => {
            let mut value = fs::read_to_string(path).map_err(|_| format!("cannot read {file}"))?;
            if value.ends_with('\n') {
                value.pop();
                if value.ends_with('\r') {
                    value.pop();
                }
            }
            Ok(value)
        }
        (Some(_), Some(_)) => Err(format!("set only one of {name} and {file}")),
        (None, None) => Err(format!("set {name} or {file}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn origins_have_one_trailing_slash(port in 1u16..=u16::MAX, label in "[a-z]{1,16}") {
            for host in ["http://127.0.0.1".to_owned(), format!("https://{label}.example")] {
                let origin = format!("{host}:{port}");
                let url = parse_base(&origin).unwrap();
                prop_assert_eq!(url.port_or_known_default(), Some(port));
                prop_assert_eq!(url.path(), "/");
                prop_assert_eq!(parse_base(&format!("{origin}/")), Some(url));
                for suffix in ["//", "/..", "/private", "?key", "#fragment"] {
                    let invalid = format!("{origin}{suffix}");
                    prop_assert!(parse_base(&invalid).is_none());
                }
            }
        }
    }

    #[test]
    fn reject_unsafe_destinations() {
        for input in [
            "http://0.0.0.0",
            "https://0.0.0.0",
            "https://[::]",
            "https://*.example",
            "https://user:secret@example.org",
            "http://192.168.1.3",
            "ftp://127.0.0.1",
            "https://example.org:0",
            "https:///example.org",
            "//example.org",
        ] {
            assert!(parse_base(input).is_none(), "{input}");
        }
    }
}
