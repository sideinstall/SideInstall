// Adapted from BariStore (MIT), src/http.rs (Url)

//! Absolute http(s):// and ws(s):// addresses, as much as a request needs.

use crate::Error;

/// Where a request goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub tls: bool,
    /// Without brackets for IPv6 literals.
    pub host: String,
    pub port: u16,
    /// Path and query, starting with `/`; never the fragment.
    pub path: String,
}

impl Url {
    pub fn parse(url: &str) -> Result<Url, Error> {
        let bad = || Error::Url(format!("not a web address: {url}"));
        if url.bytes().any(|b| b.is_ascii_control() || b == b' ') {
            return Err(bad());
        }
        let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
        let (tls, rest) = if lower.starts_with("https://") {
            (true, &url[8..])
        } else if lower.starts_with("http://") {
            (false, &url[7..])
        } else if lower.starts_with("wss://") {
            (true, &url[6..])
        } else if lower.starts_with("ws://") {
            (false, &url[5..])
        } else {
            return Err(Error::Url(format!("only http(s) and ws(s) addresses are supported: {url}")));
        };
        let rest = rest.split('#').next().unwrap_or("");
        let (authority, path) = match rest.find(['/', '?']) {
            Some(i) if rest.as_bytes()[i] == b'/' => (&rest[..i], rest[i..].to_string()),
            Some(i) => (&rest[..i], format!("/{}", &rest[i..])),
            None => (rest, "/".to_string()),
        };
        let authority = authority.rsplit('@').next().unwrap_or(authority);
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (h, after) = v6.split_once(']').ok_or_else(bad)?;
            let port = match after.strip_prefix(':') {
                Some(p) => p.parse().map_err(|_| bad())?,
                None if after.is_empty() => default_port(tls),
                None => return Err(bad()),
            };
            (h, port)
        } else {
            match authority.rsplit_once(':') {
                Some((h, p)) => (h, p.parse().map_err(|_| bad())?),
                None => (authority, default_port(tls)),
            }
        };
        if host.is_empty() || port == 0 {
            return Err(bad());
        }
        Ok(Url { tls, host: host.to_ascii_lowercase(), port, path })
    }

    /// The Host field: the port only when it is not the scheme's.
    pub fn authority(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        if self.port == default_port(self.tls) { host } else { format!("{host}:{}", self.port) }
    }

    pub fn origin(&self) -> String {
        format!("{}://{}", if self.tls { "https" } else { "http" }, self.authority())
    }

    /// `location` (a redirect's Location) read against this address.
    pub fn join(&self, location: &str) -> Result<Url, Error> {
        let lower = location.get(..8).unwrap_or(location).to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            Url::parse(location)
        } else if let Some(rest) = location.strip_prefix("//") {
            Url::parse(&format!("{}://{rest}", if self.tls { "https" } else { "http" }))
        } else if location.starts_with('/') {
            Url::parse(&format!("{}{location}", self.origin()))
        } else if location.starts_with('?') {
            let base = self.path.split('?').next().unwrap_or("/");
            Url::parse(&format!("{}{base}{location}", self.origin()))
        } else {
            let base = self.path.split('?').next().unwrap_or("/");
            let dir = base.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
            Url::parse(&format!("{}{dir}/{location}", self.origin()))
        }
    }
}

impl std::fmt::Display for Url {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", self.origin(), self.path)
    }
}

fn default_port(tls: bool) -> u16 {
    if tls { 443 } else { 80 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_joins() {
        let u = Url::parse("https://Example.com/a/b?c=d#e").unwrap();
        assert_eq!((u.tls, u.host.as_str(), u.port, u.path.as_str()), (true, "example.com", 443, "/a/b?c=d"));
        assert_eq!(u.authority(), "example.com");
        assert_eq!(Url::parse("http://127.0.0.1:8080").unwrap().path, "/");
        assert_eq!(Url::parse("http://127.0.0.1:8080").unwrap().authority(), "127.0.0.1:8080");
        assert_eq!(Url::parse("http://h:81?x=1").unwrap().path, "/?x=1");
        assert_eq!(Url::parse("http://user:pw@h/x").unwrap().host, "h");
        let v6 = Url::parse("http://[::1]:8080/x").unwrap();
        assert_eq!((v6.host.as_str(), v6.port, v6.authority()), ("::1", 8080, "[::1]:8080".to_string()));
        assert_eq!(Url::parse("https://[2001:db8::1]/").unwrap().port, 443);
        assert_eq!(u.join("/z").unwrap().path, "/z");
        assert_eq!(u.join("c").unwrap().path, "/a/c");
        assert_eq!(u.join("?q=1").unwrap().path, "/a/b?q=1");
        assert_eq!(u.join("//cdn.example.net/f").unwrap().host, "cdn.example.net");
        assert_eq!(u.join("HTTPS://other.org/q").unwrap().host, "other.org");
        assert_eq!(Url::parse("wss://ani.example/v3/x").unwrap().port, 443);
        assert_eq!(Url::parse("ws://ani.example/v3/x").unwrap().port, 80);
        assert_eq!(u.to_string(), "https://example.com/a/b?c=d");
        assert!(Url::parse("ftp://x").is_err());
        assert!(Url::parse("https://").is_err());
        assert!(Url::parse("https://h:99999/").is_err());
        assert!(Url::parse("https://h/a\r\nX: y").is_err());
        assert!(Url::parse("https://h/a b").is_err());
    }
}
