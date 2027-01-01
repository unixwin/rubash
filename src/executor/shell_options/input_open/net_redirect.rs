//! `/dev/tcp` and `/dev/udp` socket redirection helpers for `Executor`.

use super::super::*;

/// Resolve a /dev/tcp|udp port word the way GNU netopen's getaddrinfo
/// does: a numeric word is the port (an out-of-range numeric value is
/// truncated into the 16-bit sin_port by the resolver — GNU connects
/// somewhere for `99999` instead of failing), and a non-numeric word is
/// a service name looked up in /etc/services (getservbyname). Returns
/// None when the service name is unknown (EAI_SERVICE).
/// The system services database getservbyname walks: /etc/services on
/// unix; the resolver file the Windows TCP/IP stack reads on Windows
/// (rubash#1775 — resolve_net_service_port used to read /etc/services
/// unconditionally, so every service name failed on Windows with
/// "Servname not supported" even though the Windows file lists http).
/// Same file src/builtins/complete.rs consults for service-name
/// completion (rubash#1044), same fallback chain.
#[cfg(unix)]
fn services_db_path() -> std::path::PathBuf {
    std::path::PathBuf::from("/etc/services")
}

#[cfg(windows)]
fn services_db_path() -> std::path::PathBuf {
    let root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("windir"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    root.join(r"System32\drivers\etc\services")
}

fn resolve_net_service_port(port_text: &str, udp: bool) -> Option<u16> {
    // rubash#2359: an EMPTY service segment (`/dev/tcp/127.0.0.1/`)
    // still engages GNU's netopen — _netopen6 (lib/sh/netopen.c)
    // hands the empty string to getaddrinfo, which resolves it to
    // port 0, so the failure surfaces at connect time
    // (`connect: Connection refused` on the oracle, bash 5.3.20)
    // rather than as an unknown-service error.
    if port_text.is_empty() {
        return Some(0);
    }
    if let Ok(port) = port_text.parse::<u16>() {
        return Some(port);
    }
    if !port_text.is_empty() && port_text.bytes().all(|byte| byte.is_ascii_digit()) {
        return port_text
            .parse::<u32>()
            .ok()
            .map(|value| (value % 65536) as u16);
    }
    let proto = if udp { "udp" } else { "tcp" };
    let services = std::fs::read_to_string(services_db_path()).ok()?;
    for line in services.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut fields = line.split_whitespace();
        let (Some(name), Some(port_proto)) = (fields.next(), fields.next()) else {
            continue;
        };
        // GNU's service resolution is getservbyname (via getaddrinfo),
        // which matches the entry's alias column as well as its
        // primary name (rubash#1896: `www` resolves http's port,
        // `mail` smtp's). The remaining fields after port/proto are
        // the aliases.
        if name != port_text && !fields.any(|alias| alias == port_text) {
            continue;
        }
        let Some((port, service_proto)) = port_proto.split_once('/') else {
            continue;
        };
        if service_proto == proto {
            return port.parse().ok();
        }
    }
    None
}

/// A connected net-redirection endpoint in its native socket form
/// (rubash#1026). Reads go through the socket API (WSARecv/recv);
/// see Executor::connect_net_stream for why byte consumers use this
/// form instead of the handle-adopted File.
pub(in crate::executor) enum NetStream {
    Tcp(std::net::TcpStream),
    Udp(std::net::UdpSocket),
}

impl io::Read for NetStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            NetStream::Tcp(stream) => stream.read(buf),
            // UdpSocket has no Read impl; recv is its read (one
            // datagram per call, so read_to_end keeps collecting
            // until the peer closes or a read would block — the
            // same EOF profile GNU's read_comsub sees on a UDP
            // descriptor).
            NetStream::Udp(socket) => socket.recv(buf),
        }
    }
}

impl Executor {
    /// Formatted variant: the returned error already carries the
    /// `<target>: <strerror>` shape (posix_errors::path_error), matching
    /// the other open paths in this module.
    pub(in crate::executor) fn open_net_redirect(
        &self,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        self.open_net_redirect_raw(target)
            .map_err(|e| crate::posix_errors::path_error(target, e))
    }

    /// Raw variant for callers that apply posix_errors::path_error
    /// themselves (e.g. set_fd_readwrite_file's `<>` path).
    pub(in crate::executor) fn open_net_redirect_raw(
        &self,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        match self.connect_net_stream(target)? {
            NetStream::Tcp(stream) => Ok(crate::fd::RedirectFile::from(stream)),
            NetStream::Udp(socket) => Ok(crate::fd::RedirectFile::from(socket)),
        }
    }

    /// Parse and resolve a net redirect target WITHOUT connecting:
    /// the first-slash split, the service resolution and the host
    /// resolution GNU's getaddrinfo performs inside netopen, with
    /// the diagnostic pre-lines those failures carry (service name,
    /// unresolvable host; rubash#1237/#1894). Returns the protocol
    /// flag and the resolved address set.
    fn resolve_net_target(&self, target: &str) -> io::Result<(bool, Vec<std::net::SocketAddr>)> {
        let (udp, rest) = if let Some(rest) = target.strip_prefix("/dev/tcp/") {
            (false, rest)
        } else if let Some(rest) = target.strip_prefix("/dev/udp/") {
            (true, rest)
        } else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "No such file or directory",
            ));
        };
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "Invalid argument");
        // GNU netopen (lib/sh/netopen.c netopen()) splits at the
        // FIRST slash (strchr): the host is the segment before it and
        // the service is the whole remainder, slashes included —
        // `/dev/tcp/a/b/80` resolves host `a` with service `b/80`,
        // which then fails as an unknown service (rubash#1895).
        let (host, port_text) = rest.split_once('/').ok_or_else(invalid)?;
        let port: u16 = match resolve_net_service_port(port_text, udp) {
            Some(port) => port,
            None => {
                // GNU netopen's getaddrinfo failure is reported by
                // sys_error BEFORE the redirection_error line the caller
                // adds: `{name}: line {n}: {service}: Servname not
                // supported for ai_socktype` (glibc's gai_strerror text
                // for EAI_SERVICE), then `{target}: Invalid argument`
                // (rubash#1237).
                eprintln!(
                    "{}{port_text}: Servname not supported for ai_socktype",
                    self.error_prefix()
                );
                return Err(invalid());
            }
        };
        // GNU _netopen6 (lib/sh/netopen.c) resolves host and service
        // through getaddrinfo and treats its result set as
        // authoritative. A host that does not resolve is reported by
        // internal_error BEFORE the redirection_error line the caller
        // adds — `{host}: Name or service not known` (glibc's
        // gai_strerror text for EAI_NONAME) — and netopen then fails
        // with EINVAL, so the caller's line reads
        // `{target}: Invalid argument` (rubash#1894). The empty host
        // takes the same path (getaddrinfo("") is EAI_NONAME).
        let addrs: Vec<std::net::SocketAddr> = if host.is_empty() {
            Vec::new()
        } else {
            use std::net::ToSocketAddrs as _;
            match (host, port).to_socket_addrs() {
                Ok(iter) => iter.collect(),
                Err(_) => Vec::new(),
            }
        };
        if addrs.is_empty() {
            eprintln!("{}{host}: Name or service not known", self.error_prefix());
            return Err(invalid());
        }
        Ok((udp, addrs))
    }

    /// Validation-only form for the setup/probe walks. GNU opens a
    /// net redirect exactly once — at the bind (redir.c
    /// do_redirections) — but this port's in-process funnels run
    /// probe walks ahead of the bind to surface the open's errors
    /// early. For a filesystem target a probe open is unobservable;
    /// for a net target it is a real connection that eats the peer's
    /// greeting and leaves the bind's own connection reset
    /// (rubash#1950/#1967). A probe therefore resolves the target —
    /// surfacing every failure that can be known without connecting,
    /// with the same pre-lines — and leaves the connect itself to
    /// the bind's one open; a refused connection surfaces there with
    /// the same diagnostic the probe's open would have produced.
    pub(in crate::executor) fn validate_net_redirect_target(&self, target: &str) -> io::Result<()> {
        self.resolve_net_target(target).map(|_| ())
    }

    /// Parse and connect a net redirect target, returning the
    /// endpoint in its native socket form. The RedirectFile form
    /// (open_net_redirect_raw) keeps the SOCKET in an OwnedSocket for
    /// the fd machinery, and byte consumers read through this socket
    /// form, whose reads go through WSARecv/recv. The diagnostic
    /// pre-lines (service-name failure, refused connect;
    /// rubash#1237) are emitted here so both forms report
    /// identically.
    pub(in crate::executor) fn connect_net_stream(&self, target: &str) -> io::Result<NetStream> {
        let (udp, addrs) = self.resolve_net_target(target)?;
        if udp {
            // The bind family follows the RESOLVED address, not the
            // host spelling (rubash#1897): _netopen6 sockets and
            // connects the getaddrinfo result itself, so a v6-only
            // host name spelled without ':' still binds [::]:0 —
            // binding 0.0.0.0 for it made the connect target's family
            // unreachable.
            let bind_addr = if addrs[0].is_ipv6() {
                "[::]:0"
            } else {
                "0.0.0.0:0"
            };
            let socket = std::net::UdpSocket::bind(bind_addr)?;
            socket.connect(addrs[0])?;
            Ok(NetStream::Udp(socket))
        } else {
            // Connect over the resolved set (TcpStream tries each
            // address in order, like _netopen6's res loop) so the
            // connect below can only fail at connect time, never at
            // resolution time.
            let stream = std::net::TcpStream::connect(addrs.as_slice()).inspect_err(|error| {
                // GNU netopen reports a refused connect through sys_error
                // with the script name only (no line segment) BEFORE the
                // redirection_error line the caller adds:
                // `{name}: connect: Connection refused` (rubash#1237).
                if error.kind() == io::ErrorKind::ConnectionRefused {
                    eprintln!("{}connect: Connection refused", self.script_name_prefix());
                }
            })?;
            Ok(NetStream::Tcp(stream))
        }
    }
}
