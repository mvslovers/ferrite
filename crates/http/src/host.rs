//! Which requests a server serves (D227): those whose `Host` names it,
//! else 421, and those whose `Origin` it admits, else 403.
//!
//! The SE listens on the loopback interface by default, and a browser
//! that a web page drives can reach a loopback port too. The `Host`
//! check stops a page that rebinds its own name to 127.0.0.1 (DNS
//! rebinding); the `Origin` check stops a page that posts to the port
//! under the browser's name for it.
//!
//! `Host` is compared by its name alone, whatever its port (the SE API's
//! draft 6): a client that reaches the SE through `ssh -L` from another
//! local port names that port, and a page that rebinds its name is
//! refused by the name whatever port it gives.

use crate::head::Headers;

/// The names a server answers to in `Host`, on any port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authority {
    names: Vec<String>,
}

/// A `Host` value's name and port (RFC 9110 section 7.2, RFC 3986
/// section 3.2.2): a registered name or an IPv4 address, or an IPv6
/// address in brackets, and a port up to 65535, 80 where none is given.
/// `None` for a value that is not one, a request that a server answers
/// with 400 (RFC 9112 section 3.2; [`crate::head::read_request_head`]).
pub(crate) fn split(host: &str) -> Option<(&str, u16)> {
    let (name, port) = if let Some(inner) = host.strip_prefix('[') {
        let end = inner.find(']')?;
        let address = &inner[..end];
        if address.is_empty()
            || !address
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return None;
        }
        match &inner[end + 1..] {
            "" => (&host[..end + 2], None),
            rest => (&host[..end + 2], Some(rest.strip_prefix(':')?)),
        }
    } else {
        let (name, port) = match host.rsplit_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (host, None),
        };
        if !is_reg_name(name) {
            return None;
        }
        (name, port)
    };
    let port = match port {
        None | Some("") => 80,
        Some(p) if p.bytes().all(|b| b.is_ascii_digit()) => p.parse().ok()?,
        Some(_) => return None,
    };
    Some((name, port))
}

/// Whether `name` is a registered name or an IPv4 address (RFC 3986
/// `reg-name`, not empty): unreserved characters, sub-delimiters, and
/// percent-encoded octets.
fn is_reg_name(name: &str) -> bool {
    let b = name.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if b.len() > i + 2
                && b[i + 1].is_ascii_hexdigit()
                && b[i + 2].is_ascii_hexdigit() =>
            {
                i += 3;
                continue;
            }
            c if c.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=".contains(&c) => {}
            _ => return false,
        }
        i += 1;
    }
    !b.is_empty()
}

/// Whether `name` is a host's name a `Host` value can give, without a
/// port: a registered name, an IPv4 address, or an IPv6 address in
/// brackets.
pub fn is_host_name(name: &str) -> bool {
    split(name).is_some_and(|(host, _)| host.len() == name.len())
}

impl Authority {
    /// The loopback names, `127.0.0.1`, `localhost` and `[::1]`.
    pub fn loopback() -> Self {
        Self {
            names: vec!["127.0.0.1".into(), "localhost".into(), "[::1]".into()],
        }
    }

    /// Answers to `name` too: the host of `[se] listen` where it is not
    /// a loopback address, an IPv6 address in brackets, and each of
    /// `[se] host_names`.
    pub fn and(mut self, name: &str) -> Self {
        self.names.push(name.to_ascii_lowercase());
        self
    }

    /// Whether a request's `Host` value names this server, on any port;
    /// 421 if not.
    pub fn admits(&self, host: &str) -> bool {
        split(host).is_some_and(|(name, _)| self.names.iter().any(|n| n.eq_ignore_ascii_case(name)))
    }
}

/// Whether a request's `Origin` is admitted: none (a client that is not
/// a browser), or exactly one of `allowed` (`[se] allow_origins`), never
/// `null`, the Origin of a sandboxed page or a file, whoever listed it;
/// 403 if not. A browser sends `Origin` on every request that could
/// change something, a WebSocket's handshake included.
pub fn origin_admitted(headers: &Headers, allowed: &[String]) -> bool {
    match headers.count("origin") {
        0 => true,
        1 => headers
            .get("origin")
            .is_some_and(|o| o != "null" && allowed.iter().any(|a| a == o)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loopback_names_and_the_listen_name_on_any_port() {
        let a = Authority::loopback().and("SE.lab");
        for host in [
            "127.0.0.1:9950",
            "localhost:9950",
            "LocalHost:9950",
            "[::1]:9950",
            "se.lab:9950",
            "localhost:09950",
            // ssh -L from another local port names that port.
            "127.0.0.1:19950",
            "localhost:1",
            "[::1]:65535",
            "127.0.0.1",
            "localhost",
            "localhost:",
            "[::1]",
        ] {
            assert!(a.admits(host), "{host}");
        }
        for host in [
            "evil.example:9950",
            "evil.example",
            "localhost.evil.example:9950",
            "127.0.0.2:9950",
            "se.lab.:9950",
            "::1:9950",
            "::1",
            "[::1]9950",
            "[::1:9950",
            "127.0.0.1:99500",
            "127.0.0.1:65536",
            "127.0.0.1:+9950",
            "127.0.0.1:9950a",
            "127.0.0.1:9950:9950",
            ":9950",
            "",
            "a b",
            "[]",
            "[x]:9950",
            "%4:9950",
        ] {
            assert!(!a.admits(host), "{host}");
        }
        assert!(!Authority::loopback().admits("se.lab:9950"));
        assert!(Authority::loopback().and("a%41b").admits("A%41B:1"));
        assert_eq!(split("[::1]:9950"), Some(("[::1]", 9950)));
        assert_eq!(split("h"), Some(("h", 80)));
    }

    #[test]
    fn more_names_and_what_a_name_is() {
        // `[se] host_names`: the host's own names, on any port.
        let a = Authority::loopback()
            .and("0.0.0.0")
            .and("myhost")
            .and("MYhost.lan");
        for host in ["myhost:9950", "MYHOST", "myhost.lan:1", "localhost:9950"] {
            assert!(a.admits(host), "{host}");
        }
        for host in ["my:9950", "myhost.lan.example", "other:9950"] {
            assert!(!a.admits(host), "{host}");
        }
        for name in ["myhost", "myhost.lan", "192.168.1.5", "[::1]", "[fd00::5]"] {
            assert!(is_host_name(name), "{name}");
        }
        for name in [
            "",
            "myhost:9950",
            "myhost:",
            "[::1]:9950",
            "my host",
            "::1",
            "[]",
        ] {
            assert!(!is_host_name(name), "{name}");
        }
    }

    #[test]
    fn an_origin_only_where_allowed() {
        let allowed = ["http://127.0.0.1:8080".to_string()];
        let mut h = Headers::new();
        assert!(origin_admitted(&h, &allowed));
        h.add("Origin", "http://127.0.0.1:8080");
        assert!(origin_admitted(&h, &allowed));
        assert!(!origin_admitted(&h, &[]));
        h.add("Origin", "http://127.0.0.1:8080");
        assert!(!origin_admitted(&h, &allowed));
        let mut h = Headers::new();
        h.add("Origin", "null");
        assert!(!origin_admitted(&h, &allowed));
        assert!(!origin_admitted(&h, &["null".to_string()]));
        let mut h = Headers::new();
        h.add("Origin", "http://127.0.0.1:8080.evil.example");
        assert!(!origin_admitted(&h, &allowed));
    }
}
