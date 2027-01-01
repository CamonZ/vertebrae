//! Which repository a Git remote is, whatever its URL looks like.

const DEFAULT_PORTS: [(&str, u16); 4] = [("http", 80), ("https", 443), ("ssh", 22), ("git", 9418)];

/// A Git remote as `host[:port]/path`, the form Sacrum keeps a project's origin
/// in. It never holds the user, password, query or fragment of a URL.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepositoryOrigin(String);

impl RepositoryOrigin {
    /// `None` for what names no repository on a server: local paths, and URLs
    /// with a query or fragment, which Sacrum does not accept either.
    pub fn from_remote(url: &str) -> Option<Self> {
        let (host, port, path) = match url.split_once("://") {
            Some((scheme, rest)) => {
                let (authority, path) = rest.split_once('/')?;
                let (host, port) = server(scheme, authority)?;
                (host, port, path)
            }
            None => {
                let (login, path) = url.split_once(':')?;
                (without_login(login), None, path)
            }
        };
        if !is_host(host) {
            return None;
        }

        let host = host.to_ascii_lowercase();
        let path = repository_path(path)?;
        Some(Self(match port {
            Some(port) => format!("{host}:{port}/{path}"),
            None => format!("{host}/{path}"),
        }))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The host, and the port unless it is the scheme's own.
fn server<'a>(scheme: &str, authority: &'a str) -> Option<(&'a str, Option<u16>)> {
    let (_, default_port) = DEFAULT_PORTS
        .into_iter()
        .find(|(known, _)| scheme.eq_ignore_ascii_case(known))?;

    let address = without_login(authority);
    match address.split_once(':') {
        None => Some((address, None)),
        Some((host, port)) => {
            let digits = port.bytes().all(|byte| byte.is_ascii_digit());
            let port: u16 = port.parse().ok().filter(|port| digits && *port > 0)?;
            Some((host, (port != default_port).then_some(port)))
        }
    }
}

fn without_login(authority: &str) -> &str {
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
}

fn is_host(host: &str) -> bool {
    let bytes = host.as_bytes();
    let ends_well = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_alphanumeric);

    ends_well(bytes.first())
        && ends_well(bytes.last())
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(byte))
}

fn repository_path(path: &str) -> Option<&str> {
    let mut path = path.trim_matches('/');
    while let Some(shorter) = path.strip_suffix(".git") {
        if shorter.is_empty() || shorter.ends_with('/') {
            break;
        }
        path = shorter;
    }

    let is_name = |name: &str| {
        !matches!(name, "" | "." | "..")
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._~+%-".contains(&byte))
    };
    path.split('/').all(is_name).then_some(path)
}
