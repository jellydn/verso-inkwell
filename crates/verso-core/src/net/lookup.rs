//! Name lookups that survive a DNS server which mishandles IPv6 questions.
//!
//! The Kindle and Kobo builds are static musl, whose `getaddrinfo` asks for
//! both families at once and drops the IPv4 answer when the IPv6 one is
//! refused, fails or never comes: some routers refuse every AAAA question
//! without EDNS0, which musl never sends. So on musl each family is asked for
//! on its own, at the same time. Trying IPv4 only after the failure would cost
//! musl's 5 seconds on every connection, more than a send before sleep has.
//! Other systems' own lookup copes, and is used as it is.

use std::io;
use std::net::SocketAddr;
#[cfg(any(test, target_env = "musl"))]
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

/// How long the IPv6 answer may take once the IPv4 one is there.
#[cfg(any(test, target_env = "musl"))]
const GRACE: Duration = Duration::from_millis(200);

/// The addresses of `host` (a name or an IP address), in the order to try
/// them. Blocks for as long as the system's lookup does.
pub fn lookup(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    #[cfg(target_env = "musl")]
    return by_family(host, port, None);
    #[cfg(not(target_env = "musl"))]
    std::net::ToSocketAddrs::to_socket_addrs(&(host, port)).map(Iterator::collect)
}

/// What the HTTP agents resolve names with.
#[cfg(not(target_env = "musl"))]
pub(super) type SystemResolver = ureq::unversioned::resolver::DefaultResolver;
#[cfg(target_env = "musl")]
pub(super) type SystemResolver = FamilyResolver;

#[cfg(any(all(test, unix), target_env = "musl"))]
#[derive(Debug, Default)]
pub(super) struct FamilyResolver;

#[cfg(any(all(test, unix), target_env = "musl"))]
impl ureq::unversioned::resolver::Resolver for FamilyResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        _config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let bad = || ureq::Error::BadUri(uri.to_string());
        let port = uri.port_u16().or(match uri.scheme_str() {
            Some("https") => Some(443),
            Some("http") => Some(80),
            _ => None,
        });
        let (host, port) = (uri.host().ok_or_else(bad)?, port.ok_or_else(bad)?);
        // An IPv6 address keeps its brackets in a URI.
        let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
        let limit = (!timeout.after.is_not_happening()).then(|| *timeout.after);
        let found = by_family(host, port, limit).map_err(|e| match e.kind() {
            io::ErrorKind::TimedOut => ureq::Error::Timeout(timeout.reason),
            _ => ureq::Error::Io(e),
        })?;
        let mut addrs = self.empty();
        // As many as ureq's array holds.
        found.into_iter().take(16).for_each(|addr| addrs.push(addr));
        Ok(addrs)
    }
}

#[cfg(any(all(test, unix), target_env = "musl"))]
fn by_family(host: &str, port: u16, limit: Option<Duration>) -> io::Result<Vec<SocketAddr>> {
    if let Ok(ip) = host.parse() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let name = std::ffi::CString::new(host).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let ask = |family| {
        let name = name.clone();
        move || getaddrinfo(&name, port, family)
    };
    both(ask(libc::AF_INET), ask(libc::AF_INET6), limit)
}

/// Runs both lookups at once and returns what they found, IPv4 first. An IPv4
/// answer waits only [`GRACE`] for the IPv6 one. An IPv6 answer waits for IPv4
/// to finish, since the network may well not carry IPv6. Past `limit` it
/// returns what there is, or `TimedOut`.
#[cfg(any(test, target_env = "musl"))]
fn both(
    v4: impl FnOnce() -> io::Result<Vec<SocketAddr>> + Send + 'static,
    v6: impl FnOnce() -> io::Result<Vec<SocketAddr>> + Send + 'static,
    limit: Option<Duration>,
) -> io::Result<Vec<SocketAddr>> {
    let mut deadline = limit.and_then(|limit| Instant::now().checked_add(limit));
    let (tx, answers) = mpsc::channel();
    let v6_tx = tx.clone();
    let spawn = |run: Box<dyn FnOnce() + Send>| std::thread::Builder::new().name("dns-lookup".into()).spawn(run);
    spawn(Box::new(move || drop(tx.send((0, v4())))))?;
    spawn(Box::new(move || drop(v6_tx.send((1, v6())))))?;

    let mut found = [None, None];
    while found.iter().any(Option::is_none) {
        let answer = match deadline {
            Some(at) => answers.recv_timeout(at.saturating_duration_since(Instant::now())).ok(),
            None => answers.recv().ok(),
        };
        let Some((family, result)) = answer else { break };
        if family == 0 && result.is_ok() {
            let grace = Instant::now() + GRACE;
            deadline = Some(deadline.map_or(grace, |at| at.min(grace)));
        }
        found[family] = Some(result);
    }
    let (mut addrs, mut error) = (Vec::new(), None);
    for result in found {
        match result.unwrap_or_else(|| Err(io::ErrorKind::TimedOut.into())) {
            Ok(more) => addrs.extend(more),
            // Not the other family's "no such address" when one timed out.
            Err(e) if error.is_none() || e.kind() == io::ErrorKind::TimedOut => error = Some(e),
            Err(_) => {}
        }
    }
    match error {
        Some(e) if addrs.is_empty() => Err(e),
        _ => Ok(addrs),
    }
}

/// The system's lookup for one address family, with std's error text.
#[cfg(any(all(test, unix), target_env = "musl"))]
fn getaddrinfo(name: &std::ffi::CStr, port: u16, family: libc::c_int) -> io::Result<Vec<SocketAddr>> {
    // SAFETY: `addrinfo` is plain data, for which zeroes mean "unset".
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_family = family;
    hints.ai_socktype = libc::SOCK_STREAM;
    let mut list = std::ptr::null_mut();
    // SAFETY: `name` is NUL-terminated and the pointers are valid for the call.
    let code = unsafe { libc::getaddrinfo(name.as_ptr(), std::ptr::null(), &hints, &mut list) };
    if code == libc::EAI_SYSTEM {
        return Err(io::Error::last_os_error());
    }
    if code != 0 {
        // SAFETY: `gai_strerror` returns a static string for any code.
        let why = unsafe { std::ffi::CStr::from_ptr(libc::gai_strerror(code)) }.to_string_lossy();
        return Err(io::Error::other(format!("failed to lookup address information: {why}")));
    }
    let mut addrs = Vec::new();
    let mut next = list;
    // SAFETY: `next` walks the list the call made, freed once after the walk.
    // `ai_family` says which address type `ai_addr` points to; it is read
    // unaligned, so its alignment doesn't matter.
    unsafe {
        while let Some(info) = next.as_ref() {
            match info.ai_family {
                libc::AF_INET => {
                    let addr = info.ai_addr.cast::<libc::sockaddr_in>().read_unaligned();
                    addrs.push((u32::from_be(addr.sin_addr.s_addr).to_be_bytes(), port).into());
                }
                libc::AF_INET6 => {
                    let addr = info.ai_addr.cast::<libc::sockaddr_in6>().read_unaligned();
                    let ip = addr.sin6_addr.s6_addr.into();
                    addrs.push(std::net::SocketAddrV6::new(ip, port, 0, addr.sin6_scope_id).into());
                }
                _ => {}
            }
            next = info.ai_next;
        }
        libc::freeaddrinfo(list);
    }
    Ok(addrs)
}

#[cfg(test)]
mod tests {
    use super::*;

    const V4: &str = "192.0.2.10:443";
    const V6: &str = "[2001:db8::1]:443";

    /// Answers after `ms`: with `addr`, or refused when it's empty.
    fn after(ms: u64, addr: &'static str) -> impl FnOnce() -> io::Result<Vec<SocketAddr>> + Send + 'static {
        move || {
            std::thread::sleep(Duration::from_millis(ms));
            if addr.is_empty() { Err(io::Error::other("refused")) } else { Ok(vec![addr.parse().unwrap()]) }
        }
    }

    #[test]
    fn a_broken_family_neither_hides_nor_holds_up_the_other() {
        // (IPv4, IPv6, limit in ms) and what comes back.
        type Case =
            ((u64, &'static str), (u64, &'static str), Option<u64>, Result<&'static [&'static str], &'static str>);
        let cases: [Case; 8] = [
            ((0, V4), (20, V6), None, Ok(&[V4, V6])),
            ((0, V4), (0, ""), None, Ok(&[V4])),
            // The refused IPv6 question that musl retries for 5 seconds.
            ((0, V4), (5000, ""), None, Ok(&[V4])),
            ((0, ""), (300, V6), None, Ok(&[V6])),
            // IPv4 is worth waiting for: the network may not carry IPv6.
            ((300, V4), (0, V6), None, Ok(&[V4, V6])),
            ((0, ""), (0, ""), None, Err("refused")),
            ((5000, V4), (0, V6), Some(100), Ok(&[V6])),
            ((0, ""), (5000, V6), Some(100), Err("timed out")),
        ];
        for (i, (v4, v6, limit, expected)) in cases.into_iter().enumerate() {
            let started = Instant::now();
            let found = both(after(v4.0, v4.1), after(v6.0, v6.1), limit.map(Duration::from_millis));
            assert!(started.elapsed() < Duration::from_secs(3), "case {i} took {:?}", started.elapsed());
            match expected {
                Ok(addrs) => {
                    let found: Vec<String> = found.unwrap().iter().map(ToString::to_string).collect();
                    assert_eq!(found, addrs, "case {i}");
                }
                Err(why) => assert_eq!(found.unwrap_err().to_string(), why, "case {i}"),
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_resolver_takes_names_addresses_and_default_ports() {
        use ureq::unversioned::resolver::Resolver;
        for (url, expected) in [
            ("http://localhost:81/x", "127.0.0.1:81"),
            ("https://192.0.2.10/x", V4),
            ("https://[2001:db8::1]/x", V6),
            ("http://192.0.2.10", "192.0.2.10:80"),
        ] {
            let found = FamilyResolver.resolve(&url.parse().unwrap(), &Default::default(), Default::default()).unwrap();
            assert_eq!(found[0].to_string(), expected, "{url}");
        }
    }
}
