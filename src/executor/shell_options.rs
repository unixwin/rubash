use super::types::FUNCTION_STDIN;
use super::*;
use crate::executor::glob::{pathname_expand_word, PathnameExpansion};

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

/// rubash#2101: open one redirect input target. A directory is a
/// legal input in GNU (redir.c redir_open simply opens it; the child
/// receives the descriptor and only a reading child fails, with its
/// own diagnostic), but a plain Windows open refuses directories —
/// retry those with FILE_FLAG_BACKUP_SEMANTICS, the flag the identity
/// probes (src/executor/path.rs) already use to open directory
/// handles. Unix opens directories natively.
/// rubash#2276: the ENXIO error a socket's fd-alias spelling-open
/// fails with. On Unix the errno is real (the kernel raises it for
/// the magic link itself); elsewhere the GNU strerror text is the
/// payload, and posix_errors::message renders it unchanged.
pub(in crate::executor) fn enxio_error() -> io::Error {
    #[cfg(unix)]
    {
        io::Error::from_raw_os_error(libc::ENXIO)
    }
    #[cfg(not(unix))]
    {
        io::Error::new(io::ErrorKind::Other, "No such device or address")
    }
}

fn open_redirect_input_file(path: &std::path::Path) -> io::Result<File> {
    let opened = File::open(path);
    #[cfg(windows)]
    {
        if opened.is_err() && std::fs::metadata(path).is_ok_and(|meta| meta.is_dir()) {
            use std::os::windows::fs::OpenOptionsExt;
            return std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(0x0200_0000)
                .open(path);
        }
    }
    opened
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

/// The byte source behind a pump-fed simulated stream device
/// (niubash#758 generalizes rubash#1898's zero pump): a constant
/// zero stream, or the OS CSPRNG.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::executor) enum PumpSource {
    Zeros,
    Random,
}

/// Fill `buffer` from the Windows CSPRNG (BCryptGenRandom with the
/// system-preferred RNG — no algorithm handle to open or leak). The
/// entropy source behind the simulated /dev/random read face.
#[cfg(windows)]
pub(in crate::executor) fn fill_random_bytes(buffer: &mut [u8]) -> io::Result<()> {
    use windows_sys::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status))
    }
}

impl Executor {
    pub(in crate::executor) fn open_input_redirect(
        &self,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        self.open_input_redirect_impl(target, true)
    }

    /// Redirect-open validity probe (GNU redir.c open_redir_file: the open
    /// itself never reads). A registered `<(cmd)` path must not be drained
    /// by a probe — the consumer (read/cat/child stdin) does that.
    pub(in crate::executor) fn probe_input_redirect(
        &self,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        self.open_input_redirect_impl(target, false)
    }

    /// rubash#2329: positional form of the input probe for a
    /// command's own input entry — when the target is an fd-alias
    /// PATH spelling whose source fd this command's list bound
    /// earlier (redir.c:237 do_redirections), the probe opens the
    /// IN-LIST binding (a plain file, fresh), not the ambient
    /// table's entry for that fd and not the literal spelling
    /// (which names no file on Windows, and a different descriptor
    /// on Unix). A list-closed source fails like GNU's open of the
    /// dangling spelling (ENOENT). Every other verdict keeps the
    /// ambient probe.
    pub(in crate::executor) fn probe_input_redirect_positional(
        &self,
        cmd: &CommandNode,
        redirect: &Redirect,
        target: &str,
    ) -> io::Result<()> {
        if !matches!(redirect.kind, crate::parser::RedirectKind::DuplicateInput) {
            if let Some(source_fd) = redirect_target_fd(target) {
                let position = cmd
                    .redirects
                    .iter()
                    .rposition(|entry| {
                        entry.fd.unwrap_or(0) == redirect.fd.unwrap_or(0)
                            && entry.kind == redirect.kind
                            && self.expand_redirect_target(entry) == target
                    })
                    .unwrap_or(cmd.redirects.len());
                use crate::executor::external_setup::InListBinding;
                match self.in_list_binding(cmd, position, source_fd) {
                    InListBinding::File(path) => {
                        return std::fs::File::open(&path)
                            .map(|_| ())
                            .map_err(|error| crate::posix_errors::path_error(target, error));
                    }
                    InListBinding::Closed => {
                        return Err(crate::posix_errors::path_error(
                            target,
                            io::Error::from(io::ErrorKind::NotFound),
                        ));
                    }
                    InListBinding::Other
                    | InListBinding::AmbientOf(_)
                    | InListBinding::NotBound => {}
                }
            }
        }
        self.probe_input_redirect(target).map(|_| ())
    }

    /// `<> word` validity probe: r_input_output opens O_RDWR|O_CREAT with
    /// mode 0666 (make_cmd.c:682, consumed by redir.c:702 redir_open), so
    /// probing a missing name CREATES it — the open is part of the
    /// redirection's side effects (rubash#264), not just a check.
    ///
    /// The probe asks the registry first (rubash#1935/#1963/#1964):
    /// the classes with no filesystem file behind the mapped path get
    /// their own open semantics instead of a raw open of a literal
    /// path that cannot exist — a net target connects, a closed fd
    /// alias fails ENOENT (the kernel open of the alias name decides,
    /// exactly like the input ladder), a synthetic /proc entry opens
    /// or refuses by its write class, a synthetic link opens its
    /// resolved target. Only plain filesystem spellings (and the null
    /// device, whose mapped open is the device) reach the raw open.
    /// Errors are raw: callers apply posix_errors::path_error.
    pub(in crate::executor) fn probe_input_redirect_readwrite(
        &self,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        use crate::special_paths::SpecialPathClass;
        match crate::special_paths::classify_special_path(target) {
            SpecialPathClass::NetRedirect => return self.open_net_redirect_raw(target),
            // rubash#1898: the devices — <> on /dev/zero reads zeros
            // and discards writes; <> on /dev/full reads zeros (the
            // probe's File is dropped by every caller).
            SpecialPathClass::ZeroDevice => {
                return Self::zero_device_file(&target).map(crate::fd::RedirectFile::from);
            }
            // rubash#3985: the probe open is the device itself
            // (O_RDWR, r_input_output) where the platform has it.
            SpecialPathClass::FullDevice => {
                return Self::full_device_open(false, true).map(crate::fd::RedirectFile::from);
            }
            // niubash#758: <> on an entropy device reads the CSPRNG
            // stream and discards writes (the probe's File is dropped
            // by every caller, exactly like the zero arm above).
            SpecialPathClass::RandomDevice => {
                return Self::random_device_file(&target).map(crate::fd::RedirectFile::from);
            }
            SpecialPathClass::FdAlias(fd) => {
                if super::redirection::dup_source_fd_open(
                    &self.fd_table,
                    fd,
                    &std::collections::HashMap::new(),
                ) {
                    // The alias is open: GNU's open succeeds (a dup of
                    // the descriptor). The probe's File is dropped by
                    // every caller, so the null device stands in.
                    return self.create_redirect_output("/dev/null", true);
                }
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "No such file or directory",
                ));
            }
            SpecialPathClass::SyntheticProc => {
                match crate::special_paths::synthetic_proc_write_allowed(target) {
                    Some(false) => {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            "Permission denied",
                        ));
                    }
                    Some(true) => {
                        return Self::synthetic_proc_write_sink(false)
                            .map(crate::fd::RedirectFile::from);
                    }
                    None => {}
                }
            }
            SpecialPathClass::SyntheticLink => {
                match {
                    let (cwd_forms, root_forms) = self.proc_link_forms();
                    crate::special_paths::synthetic_link_target(
                        target,
                        Some(&cwd_forms),
                        Some(&root_forms),
                    )
                } {
                    Some(link) => {
                        return OpenOptions::new()
                            .read(true)
                            .write(true)
                            .open(&link.native)
                            .map(crate::fd::RedirectFile::from);
                    }
                    None => {
                        return Err(io::Error::new(
                            io::ErrorKind::NotFound,
                            "No such file or directory",
                        ));
                    }
                }
            }
            SpecialPathClass::NullDevice | SpecialPathClass::Filesystem => {}
        }
        // The `<>` open creates (O_RDWR|O_CREAT): write intent, so
        // a machine-only /etc target is created on the user layer
        // instead of opening the shared machine file (niubash#1144).
        let path = self.session_path(crate::executor::path::shell_path_to_windows_for_write(
            target,
            &self.shell_state.env_vars,
        ));
        // niubash#519: CON has no read+write handle (GENERIC_READ|
        // GENERIC_WRITE -> ERROR_INVALID_PARAMETER); the real `<>` bind
        // splits it into CONIN$/CONOUT$ (FileFd::open_readwrite_pair),
        // so probe the console's input half.
        if is_con_device_path(&path) {
            return File::open("CONIN$").map(crate::fd::RedirectFile::from);
        }
        // rubash#3268: the `<>` open is a shell-process redirect open
        // like the input face — same anchor rule for a relative
        // operand (O_RDWR|O_CREAT, the redir.c r_input_output flags;
        // an O_RDWR open of a FIFO does not block, so no rendezvous
        // carve-out is owed here).
        #[cfg(unix)]
        {
            let operand = crate::executor::path::shell_path_to_windows_for_write(
                target,
                &self.shell_state.env_vars,
            );
            if operand.is_relative() {
                if let Some(result) =
                    self.open_via_cwd_anchor(&operand, libc::O_RDWR | libc::O_CREAT, 0o666)
                {
                    return result.map(crate::fd::RedirectFile::from);
                }
            }
        }
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(&path)
            .map(crate::fd::RedirectFile::from)
    }

    /// rubash#3268: the validation-probe face of the cwd anchor. The
    /// redirect rejection gates (redirection.rs's ordered validation,
    /// command_input_scope.rs's compound probe) judge a plain Input /
    /// ReadWrite target by opening the JOINED session-cwd path in the
    /// shell process — a probe GNU never performs in the parent
    /// (do_redirections runs in the forked child, redir.c:237), so
    /// from a deleted cwd the joined spelling dies at its dead
    /// component and the gate condemns a target the inode walk would
    /// have opened. Under the anchor family's two-state rule
    /// (relative filesystem operand, the cwd path no longer resolves,
    /// the anchor naming exactly that cwd) the probe's verdict comes
    /// from the anchor instead: for Input, the rubash#1820-shaped
    /// probe (faccessat for a FIFO, one openat otherwise — the probe
    /// File is dropped unread, exactly like the joined-path gate's);
    /// for ReadWrite, one O_RDWR|O_CREAT openat, whose creation side
    /// effect is the redirection's own (rubash#264). Some(verdict)
    /// when the anchor applies — the kernel's answer stands, error
    /// included; None when the joined-path probe should run instead.
    pub(in crate::executor) fn anchored_redirect_probe(
        &self,
        target: &str,
        readwrite: bool,
    ) -> Option<io::Result<()>> {
        #[cfg(unix)]
        {
            // The empty word is not an operand: GNU's open of ""
            // fails ENOENT in the child (redir.c redir_open), and the
            // joined-path probes own that verdict — the anchor walk
            // would name "." and manufacture a success.
            if target.is_empty() {
                return None;
            }
            let fs_operand = self.redirect_target_filesystem_path(target);
            if !fs_operand.is_relative() {
                return None;
            }
            if readwrite {
                self.open_via_cwd_anchor(&fs_operand, libc::O_RDWR | libc::O_CREAT, 0o666)
                    .map(|result| result.map(|_| ()))
            } else {
                self.open_input_redirect_via_anchor(&fs_operand, false)
                    .map(|result| result.map(|_| ()))
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (target, readwrite);
            None
        }
    }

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
            let stream = std::net::TcpStream::connect(addrs.as_slice()).map_err(|error| {
                // GNU netopen reports a refused connect through sys_error
                // with the script name only (no line segment) BEFORE the
                // redirection_error line the caller adds:
                // `{name}: connect: Connection refused` (rubash#1237).
                if error.kind() == io::ErrorKind::ConnectionRefused {
                    eprintln!("{}connect: Connection refused", self.script_name_prefix());
                }
                error
            })?;
            Ok(NetStream::Tcp(stream))
        }
    }

    /// The canonical special-path dispatch for input opens (vfs audit
    /// §3.3 ladder convergence, §4.5 slice S2): walk the special-path
    /// registry in canonical order — net, null, fd alias, synthetic
    /// content — and construct the read endpoint for the target's
    /// class. Returns `None` when the target is an ordinary filesystem
    /// path, and also for a closed fd alias, whose legacy fall-through
    /// to the caller's literal open (reporting GNU's ENOENT for a
    /// dangling alias) the caller performs; returns `Some` with the
    /// open result for every other special class. Constructing each
    /// class's endpoint lives here exactly once; open points keep
    /// only their semantic pre-steps.
    fn open_classified_input(&self, target: &str) -> Option<io::Result<crate::fd::RedirectFile>> {
        // rubash#1026: /dev/tcp|udp targets connect a socket, never a
        // filesystem open (see open_net_redirect).
        if crate::special_paths::is_net_redirect_target(target) {
            return Some(self.open_net_redirect(target));
        }
        if is_null_device(target) {
            return Some(
                File::open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from)
                .map_err(|e| crate::posix_errors::path_error(target, e)),
            );
        }
        // rubash#1898: /dev/zero reads yield an unbounded stream of
        // NUL bytes, and /dev/full reads yield the same zeros — both
        // serve from the pump-fed zero source (a real handle, so
        // external children can inherit it). On Unix the construction
        // is equivalent to opening the real device.
        if crate::special_paths::is_zero_device(target)
            || crate::special_paths::is_full_device(target)
        {
            return Some(Self::zero_device_file(&target).map(crate::fd::RedirectFile::from));
        }
        // niubash#758: the entropy devices read as an unbounded
        // CSPRNG stream — the pump-fed random source (a real handle,
        // like the zero source). On Unix the construction is
        // equivalent to opening the real device.
        if crate::special_paths::is_random_device(target) {
            return Some(Self::random_device_file(&target).map(crate::fd::RedirectFile::from));
        }
        // GNU redir.c resolves /dev/std*, /dev/fd/N, /proc/self/fd/N through
        // the OS fd-alias layer — an open of fd N's target, not a
        // filesystem path open of the spelling. Windows has no /dev, so
        // resolve against the virtual fd table (niubash#118: `< /dev/stdin`
        // used to open CONIN$ and block on the console even when fd 0 was
        // a pipeline). open_fd_read_endpoint owns the endpoint-kind
        // dispatch: regular files re-open fresh, the rest dup (rubash#2256).
        if let Some(fd) = dev_stdio_redirect_fd(target) {
            // rubash#545 (cell 2): a CLOSED /dev/fd/N falls through to the
            // literal open, whose failure reports ENOENT — GNU's errno for
            // a dangling /proc/self/fd magic symlink (redir.c
            // redirection_error; the output side has the same fall-through,
            // command_input_scope.rs). A command-scoped process substitution
            // fd dies with its creating command, so `< $p` with a stored
            // `/dev/fd/63` fails `No such file or directory` like GNU.
            if self
                .fd_table
                .entries
                .get(&fd)
                .is_some_and(|entry| !entry.closed)
            {
                return Some(self.open_fd_read_endpoint(fd, target));
            }
            return None;
        }
        // SyntheticLink (rubash#1900): /proc/<pid>/exe, .../cwd and
        // .../root are magic links — the open goes to the resolved
        // target file. The session cwd (G-02; never the process-global
        // cwd) answers for self/cwd, the payload root for root. A
        // directory target (cwd, root) fails the OS open here, which
        // the caller reports like any unreadable redirect source.
        if let Some(link) = {
            let (cwd_forms, root_forms) = self.proc_link_forms();
            crate::special_paths::synthetic_link_target(target, Some(&cwd_forms), Some(&root_forms))
        } {
            return Some(
                open_redirect_input_file(std::path::Path::new(&link.native))
                    .map(crate::fd::RedirectFile::from),
            );
        }
        // Q11 /proc P1 (docs/proc-vfs-plan.md hook B): synthetic /proc files
        // serve as a pre-filled pipe converted to a File; reads hit EOF at
        // content end, matching procfs static-snapshot semantics.
        if let Some(content) = crate::special_paths::synthetic_proc_content(target) {
            return Some(
                Self::synthetic_content_file(target, content).map(crate::fd::RedirectFile::from),
            );
        }
        None
    }

    /// Materialize synthetic content as a readable File: a pipe fed from
    /// `content` whose write side closes at content end, so reads hit EOF
    /// matching procfs static-snapshot semantics.
    ///
    /// rubash#4522: Windows anonymous pipes default to a 4 KiB kernel buffer,
    /// so writing `content` synchronously before returning `reader` deadlocks
    /// whenever a synthetic `/proc` snapshot (such as `/proc/self/environ` or
    /// `/proc/cpuinfo` on a many-core host) exceeds 4 KiB. Keep the zero-thread
    /// fast path for small snapshots and pump larger payloads from a helper
    /// thread that exits cleanly on EOF or early reader close (`BrokenPipe`).
    fn synthetic_content_file(target: &str, content: Vec<u8>) -> io::Result<File> {
        use std::io::Write as _;
        const INLINE_PIPE_LIMIT: usize = 4096;
        let (reader, mut writer) = std::io::pipe()?;
        if content.len() <= INLINE_PIPE_LIMIT {
            writer
                .write_all(&content)
                .map_err(|e| crate::posix_errors::path_error(target, e))?;
            drop(writer); // close write side: reader sees EOF after content
        } else {
            std::thread::Builder::new()
                .name("rubash-proc-pipe".to_string())
                .spawn(move || {
                    let _ = writer.write_all(&content);
                })
                .map_err(|e| crate::posix_errors::path_error(target, e))?;
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::{FromRawHandle as _, IntoRawHandle as _};
            let handle = reader.into_raw_handle();
            Ok(unsafe { File::from_raw_handle(handle) })
        }
        #[cfg(unix)]
        {
            use std::os::unix::io::{FromRawFd as _, IntoRawFd as _};
            let fd = reader.into_raw_fd();
            Ok(unsafe { File::from_raw_fd(fd) })
        }
    }

    /// rubash#1935: the write side of a 0644-class synthetic /proc
    /// entry (`/proc/self/status`, `/proc/self/cmdline`). GNU's open
    /// of the real entry succeeds and only the WRITE fails (EINVAL),
    /// but no Windows handle reproduces a per-write EINVAL, so writes
    /// land in a throwaway temp file. That removes the two failure
    /// shapes this family exists for — ENOENT (no service face at
    /// all) and a phantom enclave file created at the mapped literal
    /// path — while keeping the observable contract: the open
    /// succeeds, and the generated snapshot stays the only read truth
    /// (on GNU the failed write never alters what a later read of
    /// the entry serves either). Unique per call: two opens of the
    /// entry are two open file descriptions. Delete-on-close where
    /// the platform supports it.
    pub(in crate::executor) fn synthetic_proc_write_sink(append: bool) -> io::Result<File> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SINK_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SINK_SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("rubash-proc-sink-{}-{seq}", std::process::id()));
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        if append {
            options.append(true);
        } else {
            options.truncate(true);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            // FILE_FLAG_DELETE_ON_CLOSE: the sink must not outlive
            // the descriptor that owns it.
            options.custom_flags(0x0400_0000);
        }
        let file = options.open(&path)?;
        #[cfg(unix)]
        {
            // The descriptor stays valid after the name is unlinked.
            let _ = std::fs::remove_file(&path);
        }
        Ok(file)
    }

    /// rubash#3985: one open of the /dev/full device itself, for
    /// the create / append / readwrite-probe contracts that used
    /// to take the temp-file sink on every platform. GNU redir_open
    /// (redir.c:725) consults only its special-filename list
    /// (/dev/fd, /dev/std*, /dev/tcp|udp) and opens anything else
    /// — /dev/full included — with a plain open(2): the open
    /// succeeds and only the write fails, ENOSPC, in whoever holds
    /// the descriptor. Where the platform has the kernel device
    /// (unix), open it: the File IS the device, no temp file rides
    /// the contract, and a temp dir that rejects creates cannot
    /// refuse the redirect at binding time with the sink's raw
    /// EACCES. Only where no device backs the spelling (the
    /// Windows simulation) does the #1898 sink stand in, as
    /// before.
    pub(in crate::executor) fn full_device_open(append: bool, read: bool) -> io::Result<File> {
        #[cfg(unix)]
        {
            let mut options = OpenOptions::new();
            options.write(true);
            if read {
                options.read(true);
            }
            if append {
                options.append(true);
            }
            options.open("/dev/full")
        }
        #[cfg(not(unix))]
        {
            let _ = read;
            Self::synthetic_proc_write_sink(append)
        }
    }

    /// rubash#1898: a readable File that yields an unbounded stream
    /// of NUL bytes — the /dev/zero (and /dev/full) read face. Unix
    /// hosts have the real devices: opening the target IS GNU's
    /// semantics, an unbounded kernel-owned zero source. Windows has
    /// no zero device, so a pump thread feeds a pipe, following the
    /// process-substitution streaming precedent: consumers get a
    /// real handle (external children can inherit it), reads never
    /// see EOF, and the pump exits on a broken pipe once the last
    /// reader closes.
    pub(in crate::executor) fn zero_device_file(target: &str) -> io::Result<File> {
        #[cfg(unix)]
        {
            File::open(target)
        }
        #[cfg(windows)]
        {
            let _ = target;
            Self::pump_device_file(PumpSource::Zeros)
        }
    }

    /// niubash#758: a readable File that yields an unbounded stream
    /// of CSPRNG bytes — the /dev/random and /dev/urandom read face.
    /// The zero device's construction with a different byte source:
    /// on Unix the real device opens; on Windows a pump thread feeds
    /// a pipe from BCryptGenRandom (the OS CSPRNG — the same source
    /// the platform's own runtimes seed from). If the CSPRNG call
    /// fails the pump ends and the reader sees EOF rather than
    /// fabricated bytes: an entropy face that invents its bytes is
    /// worse than a short stream.
    pub(in crate::executor) fn random_device_file(target: &str) -> io::Result<File> {
        #[cfg(unix)]
        {
            File::open(target)
        }
        #[cfg(windows)]
        {
            let _ = target;
            Self::pump_device_file(PumpSource::Random)
        }
    }

    /// The pump-fed pipe behind the simulated stream devices
    /// (rubash#1898's precedent, generalized by niubash#758): a
    /// writer thread fills the pipe from `source` until the last
    /// reader closes (broken pipe ends the thread).
    #[cfg(windows)]
    fn pump_device_file(source: PumpSource) -> io::Result<File> {
        use std::io::Write as _;
        let (reader, mut writer) = std::io::pipe()?;
        std::thread::spawn(move || match source {
            PumpSource::Zeros => {
                const ZEROS: [u8; 8192] = [0u8; 8192];
                while writer.write_all(&ZEROS).is_ok() {}
            }
            PumpSource::Random => {
                let mut chunk = [0u8; 8192];
                while fill_random_bytes(&mut chunk).is_ok() && writer.write_all(&chunk).is_ok() {}
            }
        });
        use std::os::windows::io::{FromRawHandle as _, IntoRawHandle as _};
        let handle = reader.into_raw_handle();
        Ok(unsafe { File::from_raw_handle(handle) })
    }

    fn open_input_redirect_impl(
        &self,
        target: &str,
        consume: bool,
    ) -> io::Result<crate::fd::RedirectFile> {
        // rubash#1950: a probe (consume == false) must not open a net
        // target either — the classified ladder would CONNECT, a real
        // connection the probe drops unread: it eats the peer's
        // greeting, and the bind phase's one real open (GNU's only
        // open, redir.c do_redirections) is left talking to a reset
        // stream. Validate by resolution instead — the #1820 FIFO
        // carve-out's rule: the probe asks every question the open
        // can answer without performing it, the bind performs the
        // open. Every probe caller drops the returned File unread,
        // so the /dev/null stand-in is inert.
        if !consume && crate::special_paths::is_net_redirect_target(target) {
            self.validate_net_redirect_target(target)
                .map_err(|e| crate::posix_errors::path_error(target, e))?;
            return File::open(shell_path_to_windows(
                "/dev/null",
                &self.shell_state.env_vars,
            ))
            .map(crate::fd::RedirectFile::from);
        }
        if let Some(opened) = self.open_classified_input(target) {
            return opened;
        }
        // niubash#177: an input operand under the virtual system root may
        // exist only under its Windows executable spelling (`/usr/bin/seq`
        // backs onto `seq.exe`). Resolve with the same exists-first,
        // existence-checked rule the argv funnel applies, so `< /usr/bin/seq`
        // opens the same file `test -f /usr/bin/seq` says exists; the
        // POSIX target word is kept for diagnostics. A path that exists
        // (or misses under both spellings) keeps the plain mapped form.
        let win_path = self.session_path(crate::executor::path::windows_operand_file_path(
            self.redirect_target_filesystem_path(target),
            &self.shell_state.env_vars,
        ));
        // A spawned child reading a `<(cmd)` carrier must get the stream's
        // REMAINING bytes — GNU hands it a dup of the shared pipe offset,
        // so the parent's next open sees what the child left
        // (subst.c:7143). Serve the remainder through a fresh temp and
        // advance the shared offset.
        if consume {
            if let Some(bytes) = self.procsub_stream_take(&win_path) {
                let path = self
                    .write_process_substitution_temp_bytes(&bytes)
                    .map_err(|_| {
                        io::Error::new(io::ErrorKind::Other, "failed to materialize input")
                    })?;
                // rubash#1691: this fresh carrier backs the returned
                // File only — park the path so the per-command procsub
                // finish removes it once the consumer is done.
                self.shell_state
                    .procsub_adhoc_carriers
                    .borrow_mut()
                    .push(path.clone());
                return File::open(&path)
                    .map(crate::fd::RedirectFile::from)
                    .map_err(|e| crate::posix_errors::path_error(target, e));
            }
        }
        // rubash#1820: a probe (consume == false) must not open a FIFO.
        // The throwaway open consumes the rendezvous pairing the bind
        // phase's one real open — GNU's only open (redir.c
        // do_redirection_internal) — then waits for in vain; even a
        // nonblocking probe open/close could release a writer parked
        // in its own bind open and strand it readerless. Validate with
        // access(2) instead: the same existence/permission verdict, no
        // fd taken. Every probe caller drops the returned File unread,
        // so the /dev/null stand-in is inert.
        #[cfg(unix)]
        if !consume && redirect_path_is_fifo(&win_path) {
            if let Some(error) = redirect_fifo_access_error(&win_path, false) {
                return Err(crate::posix_errors::path_error(target, error));
            }
            return File::open("/dev/null")
                .map(crate::fd::RedirectFile::from)
                .map_err(|e| crate::posix_errors::path_error(target, e));
        }
        // rubash#1903: the one real open of a WinuxCmd fifo marker is
        // the read side of the named-pipe rendezvous (it blocks until
        // a writer connects, like GNU's O_RDONLY fifo open). Probes
        // (consume == false) skip this arm on purpose: their fallthrough
        // File::open below opens the marker *file*, which validates
        // existence without consuming the pairing — the Windows twin
        // of the #1820 probe carve-out above, except that opening the
        // marker is itself inert because the rendezvous lives in the
        // pipe, not the marker.
        #[cfg(windows)]
        if consume && crate::winuxcmd_fifo::path_is_winuxcmd_fifo(&win_path) {
            return crate::winuxcmd_fifo::open_winuxcmd_fifo_read(&win_path, &|| {
                crate::winuxcmd_fifo::fifo_wait_interrupted(&self.shell_state.env_vars)
            })
            .map(crate::fd::RedirectFile::from)
            .map_err(|e| crate::posix_errors::path_error(target, e));
        }
        // rubash#3268: the plain-filesystem fallthrough opens the
        // target IN THE SHELL PROCESS through the joined session-cwd
        // string — the one open GNU never performs in the parent
        // (redir.c:237 do_redirections runs in the forked child,
        // whose inherited cwd is the directory inode itself). Once
        // that directory is unlinked, the joined spelling dies at
        // its dead component while the same relative operand still
        // resolves from the inode; spend the cwd anchor for the open
        // under the anchor family's two-state rule, exactly like the
        // emulated-cat read face (read_via_cwd_anchor).
        #[cfg(unix)]
        {
            let fs_operand = self.redirect_target_filesystem_path(target);
            if fs_operand.is_relative() {
                if let Some(result) = self.open_input_redirect_via_anchor(&fs_operand, consume) {
                    return result
                        .map(crate::fd::RedirectFile::from)
                        .map_err(|e| crate::posix_errors::path_error(target, e));
                }
            }
        }
        open_redirect_input_file(&win_path)
            .map(crate::fd::RedirectFile::from)
            .map_err(|e| crate::posix_errors::path_error(target, e))
    }

    /// rubash#2256: the path an open of fd `fd`'s alias spelling
    /// (`/dev/fd/N`, `/proc/self/fd/N`, the stdio spellings) re-opens,
    /// when the descriptor's endpoint is a regular file. GNU's alias
    /// open is the plain open() of the magic link (redir.c's RF_DEVFD
    /// dup special case at redir.c:603/:629 compiles only without
    /// HAVE_DEV_FD), so it is judged against the descriptor's TARGET:
    /// the read endpoint answers first, then the write endpoint (a
    /// write-only file fd's target re-opens for reading too — the
    /// #1963 fallback in the stream serve below relies on that).
    /// fd 0's inherited endpoint has no FileFd, so the process
    /// stdin's own disk path answers when stdin is a regular file;
    /// the inherited stdout/stderr endpoints (fd 1/2) answer the
    /// same way through their process handles (rubash#2359).
    /// Every other endpoint kind (pipe, socket, device, byte
    /// channel) cannot be re-opened and yields None: the alias open
    /// keeps the dup/stream serve. The inherited-stdin arm below is
    /// the one exception for devices: fd 0's own disk path answers
    /// for a character device as well as a regular file (rubash#2359),
    /// because the process handle names the device path directly.
    pub(in crate::executor) fn fd_alias_reopen_path(&self, fd: u32) -> Option<PathBuf> {
        if let Some(FdReadEndpoint::File(file_fd)) = self.fd_table.read_endpoint(fd) {
            if file_fd.reopens_fresh() {
                return Some(file_fd.path.clone());
            }
        }
        // rubash#2502: a stage-0 materialized copy (see
        // FdReadEndpoint::bytes_with_origin) stands in for the
        // regular-file descriptor it was drained from; the alias
        // open re-opens that file fresh, as GNU's open of the magic
        // link does against the live descriptor (redir.c:725). The
        // origin answers only while it still names a regular file —
        // an unlinked origin keeps the copy's own serve.
        if let Some(path) = self
            .fd_table
            .read_endpoint(fd)
            .and_then(|endpoint| endpoint.text_origin_path())
        {
            if std::fs::metadata(&path).is_ok_and(|meta| meta.is_file()) {
                return Some(path);
            }
        }
        if let Some(FdWriteEndpoint::File(file_fd)) = self.fd_table.write_endpoint(fd) {
            if file_fd.reopens_fresh() {
                return Some(file_fd.path.clone());
            }
        }
        // The inherited-stdin arm: fd 0 itself, and every dup of it
        // (`exec 3<&0`) — the dup names the same open file
        // description, so the alias open resolves through the
        // process stdin handle whatever number carries it
        // (rubash#2359: `exec 3<&0; echo x > /dev/fd/3` with stdin a
        // regular file failed EBADF where GNU opens the file fresh).
        if matches!(
            self.fd_table.read_endpoint(fd),
            Some(FdReadEndpoint::InheritedProcessStdin)
        ) {
            // rubash#2359: a character device answers too, but
            // disk_file_path cannot name one — it answers regular
            // files only, by design (fd/unix.rs: its is_disk_file
            // gate returns None for devices). GNU's open of
            // /dev/stdin with stdin a device (/dev/null, a tty)
            // opens the device fresh — `echo x > /dev/stdin` with
            // stdin /dev/null succeeds and the bytes are discarded —
            // while the dup serve this resolver feeds cannot write
            // through a read endpoint at all (the builtin's flush
            // failed EBADF). The device path comes from the magic
            // link itself on unix; pipes and sockets earn no path
            // here because their link text is the kernel's
            // pipe:[ino] / socket:[ino] form, whose metadata lookup
            // fails below, so the complementary-end shapes keep the
            // dup serve (the engine's remaining model gap — the
            // pipe's other end exists only in the kernel).
            let path =
                crate::fd::disk_file_path(crate::fd::process_std_handle(0)).or_else(|| {
                    #[cfg(unix)]
                    {
                        std::fs::read_link("/proc/self/fd/0").ok()
                    }
                    #[cfg(not(unix))]
                    {
                        None
                    }
                })?;
            let stdin_reopens = std::fs::metadata(&path).is_ok_and(|meta| {
                if meta.is_file() {
                    return true;
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::FileTypeExt;
                    return meta.file_type().is_char_device();
                }
                #[cfg(not(unix))]
                {
                    return false;
                }
            });
            if stdin_reopens {
                return Some(path);
            }
        }
        // rubash#2359: the fd-1/fd-2 twins of the fd-0 arm above.
        // The inherited process stdout/stderr endpoints carry no
        // FileFd either, so without these arms `/dev/stdout`,
        // `/dev/stderr`, `/dev/fd/1` and `/dev/fd/2` never resolved
        // to their target file: every gated fresh-open face fell
        // back to the shared-description serve, and the noclobber
        // refusal GNU applies to the resolved regular file
        // (redir.c:676 noclobber_open's stat gate, reached because
        // the stdio spellings take redir_open's plain open on a
        // HAVE_DEV_STDIN build) never fired for them — `set -C;
        // echo x > /dev/stdout` with stdout a regular file clobbered
        // where GNU refuses (bash 5.3.20 oracle probes). The
        // routing walk had a private copy of this resolution
        // (open_command_output_target's stdio fallback) without
        // the gate; the resolver is the one home, so the gate now
        // rides every face that asks it.
        // Any fd whose write endpoint IS the process stdout/stderr
        // resolves the same way — fds 1 and 2 themselves, and every
        // dup of them (`exec 3>&1`): the alias open names the dup'd
        // open file description, not the descriptor number, so a
        // numbered spelling of a stdout-bound fd re-opens stdout's
        // file (and takes the noclobber refusal under `set -C`)
        // exactly like /dev/stdout itself (rubash#2359: the stage
        // shape `echo x > /dev/fd/3 | cat` with `3>&1` and stdout a
        // regular file wrote through where GNU refuses).
        if matches!(
            self.fd_table.write_endpoint(fd),
            Some(FdWriteEndpoint::Stdout)
        ) {
            let path = crate::fd::disk_file_path(crate::fd::process_std_handle(1))?;
            if std::fs::metadata(&path).is_ok_and(|meta| meta.is_file()) {
                return Some(path);
            }
        }
        if matches!(
            self.fd_table.write_endpoint(fd),
            Some(FdWriteEndpoint::Stderr)
        ) {
            let path = crate::fd::disk_file_path(crate::fd::process_std_handle(2))?;
            if std::fs::metadata(&path).is_ok_and(|meta| meta.is_file()) {
                return Some(path);
            }
        }
        None
    }

    /// rubash#2385: the write endpoint a WRITE-MODE spelling open
    /// of fd `fd` yields when the fd's stream is a pipe — GNU's
    /// open() of the magic link attaches to the pipe's OTHER end
    /// (redir.c redir_open's plain open, redir.c:725), so the open
    /// succeeds even though the descriptor itself is read-only, and
    /// the bytes land in the very stream the read end serves. The
    /// alias layer's third question, after `fd_alias_reopen_path`
    /// (fresh open) and `fd_alias_spelling_open_error` (ENXIO):
    /// callers consult it only where those two have declined and no
    /// write endpoint exists to share — a descriptor WITH a write
    /// endpoint keeps the dup/shared serve, and a dup INSTRUCTION
    /// (`>&N`) never consults it at all (a dup of a read end keeps
    /// failing EBADF at the write, GNU's dup2 semantics).
    ///
    /// By the fd's READ endpoint kind (endpoint-keyed, never
    /// number-keyed — a dup of stdin carries InheritedProcessStdin,
    /// so its alias resolves to stdin's pipe exactly like
    /// /dev/stdin's):
    /// - a materialized byte channel (`Text` /
    ///   `ProcessSubstitution`) pairs with
    ///   `FdWriteEndpoint::PipeChannel` over the SAME queue;
    /// - a handle-backed FIFO (a streamed procsub's real pipe, an
    ///   inherited pipe fd, a coproc's stdout pipe, the process
    ///   stdin when it is a pipe) pairs, on unix, with the kernel's
    ///   own complementary end — `crate::fd::complementary_write_file`
    ///   performs the magic-link open GNU performs — wrapped as a
    ///   plain File endpoint so every downstream face already knows
    ///   how to carry it. Off unix there is no such open and the
    ///   resolver declines (the pre-#2385 EBADF stands there for
    ///   kernel pipes; in-memory channels still resolve);
    /// - every other kind (regular file, socket, directory, device)
    ///   declines: the existing arms own those opens.
    /// rubash#2385: the pure predicate twin of
    /// `fd_alias_complementary_write_endpoint` — whether a write-mode
    /// spelling open of `fd` would mint a complementary end, without
    /// performing the kernel-pipe magic open. Judgment faces (the
    /// ordered walk's dup shortcut) consult it to decline shapes
    /// that are opens, not dups; the resolver itself stays the only
    /// place that mints the endpoint.
    pub(in crate::executor) fn fd_alias_complementary_write_available(&self, fd: u32) -> bool {
        match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::Text(_)) | Some(FdReadEndpoint::ProcessSubstitution(_)) => true,
            Some(FdReadEndpoint::File(file)) => crate::fd::is_pipe_handle(file.handle),
            Some(FdReadEndpoint::CoprocStdout { fd: file, .. }) => {
                crate::fd::is_pipe_handle(file.handle)
            }
            Some(FdReadEndpoint::InheritedProcessStdin) => {
                crate::fd::is_pipe_handle(crate::fd::process_std_handle(0))
            }
            _ => false,
        }
    }

    pub(in crate::executor) fn fd_alias_complementary_write_endpoint(
        &self,
        fd: u32,
    ) -> Option<FdWriteEndpoint> {
        match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::Text(input))
            | Some(FdReadEndpoint::ProcessSubstitution(input)) => {
                Some(FdWriteEndpoint::PipeChannel(PipeChannelEnd(input)))
            }
            Some(FdReadEndpoint::File(file)) => crate::fd::complementary_write_file(file.handle)
                .map(|opened| FdWriteEndpoint::File(FileFd::from_file(opened, file.path.clone()))),
            Some(FdReadEndpoint::CoprocStdout { fd: file, .. }) => {
                crate::fd::complementary_write_file(file.handle).map(|opened| {
                    FdWriteEndpoint::File(FileFd::from_file(opened, file.path.clone()))
                })
            }
            Some(FdReadEndpoint::InheritedProcessStdin) => {
                let handle = crate::fd::process_std_handle(0);
                crate::fd::complementary_write_file(handle).map(|file| {
                    FdWriteEndpoint::File(FileFd::from_file(file, PathBuf::from("/dev/stdin")))
                })
            }
            _ => None,
        }
    }

    /// rubash#2276: the error a spelling-open of fd `fd`'s alias
    /// (`/dev/fd/N`, `/dev/stdin`, ...) must fail with when the fd's
    /// endpoint is a connected socket — ENXIO — or None when the
    /// endpoint takes the ordinary alias rules. On a HAVE_DEV_FD
    /// build GNU performs no descriptor resolution at all: the
    /// spelling is a plain open() of the fd magic link
    /// (do_redirections' r_input/r_output arms via redir_open), and
    /// the kernel refuses to open a socket's magic link with ENXIO
    /// (`cat /dev/fd/3` on a /dev/tcp-connected fd 3 reports
    /// `No such device or address`, GNU 5.3.20 oracle). A pipe's
    /// magic link attaches and a regular file's re-opens, so only
    /// the socket kind fails. Descriptor faces are NOT spelling
    /// opens and never consult this: `<&N` still dups a socket and
    /// `read -u N` still reads it.
    pub(in crate::executor) fn fd_alias_spelling_open_error(&self, fd: u32) -> Option<io::Error> {
        let socket = match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::File(file)) => {
                file.is_socket || crate::fd::is_socket_handle(file.handle)
            }
            _ => false,
        } || match self.fd_table.write_endpoint(fd) {
            Some(FdWriteEndpoint::File(file)) => {
                file.is_socket || crate::fd::is_socket_handle(file.handle)
            }
            _ => false,
        };
        socket.then(enxio_error)
    }

    /// rubash#2256: bind fd 0 to a fresh open of fd `source_fd`'s
    /// alias target when that endpoint re-opens fresh (the function
    /// call face, whose save/restore bookkeeping the caller owns);
    /// false when the endpoint keeps the dup model or the fresh
    /// open fails, leaving the caller's dup bind to proceed.
    pub(in crate::executor) fn bind_fd0_fresh_alias(&mut self, source_fd: u32) -> bool {
        let Some(path) = self.fd_alias_reopen_path(source_fd) else {
            return false;
        };
        match FileFd::open_read(path) {
            Ok(fresh) => {
                self.set_fd_input_file(0, fresh, false);
                true
            }
            Err(_) => false,
        }
    }

    /// Open fd `fd`'s endpoint the way an open of its alias spelling
    /// does (rubash#2256): a regular-file endpoint re-opens its
    /// target path — a fresh open file description at offset 0, the
    /// source descriptor's offset untouched — and every other
    /// endpoint kind takes the stream serve. A fresh open that
    /// fails (the file was unlinked while open: GNU's magic-link
    /// open still succeeds through the descriptor) falls back to
    /// the stream serve rather than failing the alias open.
    pub(in crate::executor) fn open_fd_read_endpoint(
        &self,
        fd: u32,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        // rubash#2276: a socket endpoint's spelling-open fails ENXIO
        // before any serve — the dup/stream fallback below is the
        // pipe rule, not the socket rule. (Descriptor-dup faces —
        // the `<&N` arm in apply_external_stdin_redirect and the
        // own-input-binding replay — call open_fd_read_endpoint_stream
        // directly since rubash#2530, so a dup never passes through
        // this spelling-open dispatch at all.)
        if let Some(error) = self.fd_alias_spelling_open_error(fd) {
            return Err(error);
        }
        if let Some(path) = self.fd_alias_reopen_path(fd) {
            if let Ok(file) = File::open(&path) {
                return Ok(crate::fd::RedirectFile::from(file));
            }
        }
        // rubash#3792: the #1963 alias fallback moved here from the
        // stream serve below — it belongs to the ALIAS shape only.
        // The stream serve is the `<&N` dup model (see its docs): a
        // dup serves the descriptor's own description, and a
        // write-only description's reads fail EBADF — it must never
        // re-open the descriptor's path for reading. The alias open
        // keeps its old answer: a file binding re-opens its path
        // (tried above; the retry here only re-reports the failure
        // for an unlinked target), any other open descriptor reads
        // EOF off the null device, and a descriptor with no endpoint
        // at all keeps the EBADF answer.
        if self.fd_table.read_endpoint(fd).is_none() {
            match self.fd_table.write_endpoint(fd) {
                Some(FdWriteEndpoint::File(file)) => {
                    return File::open(&file.path)
                        .map(crate::fd::RedirectFile::from)
                        .map_err(|e| crate::posix_errors::path_error(target, e));
                }
                Some(_) => {
                    return File::open(shell_path_to_windows(
                        "/dev/null",
                        &self.shell_state.env_vars,
                    ))
                    .map(crate::fd::RedirectFile::from);
                }
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("{target}: Bad file descriptor"),
                    ));
                }
            }
        }
        self.open_fd_read_endpoint_stream(fd, target)
    }

    /// The stream serve behind [`Executor::open_fd_read_endpoint`]:
    /// a duplicate of the endpoint's own description (shared
    /// offset), the materialized remainder for byte-channel
    /// endpoints. This is the right model for the `<&N` dup
    /// instruction and for consumers of the descriptor's own stream
    /// (fd 0's ambient stdin), never for an alias-spelling open of a
    /// regular file — that dispatch lives in the caller above.
    pub(in crate::executor) fn open_fd_read_endpoint_stream(
        &self,
        fd: u32,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        match self.fd_table.read_endpoint(fd) {
            // DuplicateHandle shares the kernel file object: the child sees
            // the fd at its current offset (POSIX open file description).
            Some(FdReadEndpoint::File(file_fd)) => file_fd
                .duplicate_redirect_file()
                .map_err(|e| crate::posix_errors::path_error(&file_fd.path.to_string_lossy(), e)),
            // rubash#1659: a coproc pipe read end is handle-backed
            // exactly like a file (its FileFd carries the pipe
            // handle); every sibling reader (read_all_bytes,
            // take_buffered_input_line, inherited_async_stdin)
            // already serves it, but this helper dropped it to
            // Bad file descriptor — so mapfile's `<&${COPROC[0]}`
            // string channel failed and fell through to reading
            // inherited process stdin (a hang on a held-open
            // pipe, or 0 lines on /dev/null).
            Some(FdReadEndpoint::CoprocStdout { fd: file_fd, .. }) => file_fd
                .duplicate_redirect_file()
                .map_err(|e| crate::posix_errors::path_error(&file_fd.path.to_string_lossy(), e)),
            Some(FdReadEndpoint::Text(_)) | Some(FdReadEndpoint::ProcessSubstitution(_)) => {
                let bytes = self
                    .virtual_fd_stdin_remaining_bytes(fd)
                    .unwrap_or_default();
                // GNU hands the child a dup of the same open file
                // description: bytes the child reads move the shared
                // offset — drain the source so the next consumer sees
                // the remainder, not a replay (procsub.tests
                // count_lines → 1,0,0,0,0).
                self.fd_table.drain_input_to_eof(fd);
                let path = self
                    .write_process_substitution_temp_bytes(&bytes)
                    .map_err(|_| {
                        io::Error::new(io::ErrorKind::Other, "failed to materialize fd input")
                    })?;
                // rubash#1691: same ad-hoc carrier bookkeeping as
                // open_input_redirect's consume branch.
                self.shell_state
                    .procsub_adhoc_carriers
                    .borrow_mut()
                    .push(path.clone());
                File::open(&path).map(crate::fd::RedirectFile::from)
            }
            Some(FdReadEndpoint::InheritedProcessStdin) => {
                super::inherited_stdin::duplicate_process_stdin().map(crate::fd::RedirectFile::from)
            }
            _ => {
                // rubash#3792: no read endpoint — the descriptor is
                // closed, or open write-only. This serve is the `<&N`
                // dup model (see the fn docs): it hands the consumer
                // the descriptor's OWN description, and a write-only
                // description's reads fail EBADF exactly as GNU's
                // dup2'd child reads do (redir.c:1193). The #1963
                // alias re-open (a fresh open of the descriptor's
                // target path) used to live here and served a dup of
                // a write-only fd with the file's content — the
                // emulated-cat face of #3792. It now lives in
                // open_fd_read_endpoint above, the alias dispatch,
                // where it belongs; a dup never passes through it.
                Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{target}: Bad file descriptor"),
                ))
            }
        }
    }

    /// Drain a fd-table read endpoint to bytes (rubash#2793): the
    /// socket-aware form of the `read_to_end` the stdin text channel
    /// performs on the stream `open_fd_read_endpoint_stream` returns.
    /// A netopen endpoint's File wraps a SOCKET handle, and std's
    /// `File::read_to_end` reaches ReadFile, which rejects an
    /// overlapped socket with ERROR_INVALID_PARAMETER (rubash#1976)
    /// — the channel declined and the consumer saw an empty stdin
    /// (or the emulation declined and the command fell through to a
    /// foreign spawn that failed the same way). Socket endpoints
    /// drain through `crate::fd::read_some` (recv) until EOF instead;
    /// every other endpoint keeps the existing shared-offset dup +
    /// `read_to_end` exactly. Partial bytes survive a later hard
    /// error, like the call sites' existing `is_err() &&
    /// buf.is_empty()` decline; a hard error with zero bytes read
    /// is the Err (the call sites decline the text channel on it).
    pub(in crate::executor) fn read_fd_read_endpoint_bytes(
        &self,
        fd: u32,
        target: &str,
    ) -> io::Result<Vec<u8>> {
        #[cfg(windows)]
        if let Some(FdReadEndpoint::File(file_fd)) = self.fd_table.read_endpoint(fd) {
            if file_fd.is_socket || crate::fd::is_socket_handle(file_fd.handle) {
                let mut out = Vec::new();
                loop {
                    match crate::fd::read_some(file_fd.handle, 8192) {
                        Ok(chunk) if chunk.is_empty() => break,
                        Ok(chunk) => out.extend_from_slice(&chunk),
                        Err(error) => {
                            if out.is_empty() {
                                return Err(error);
                            }
                            break;
                        }
                    }
                }
                return Ok(out);
            }
        }
        let mut file = self.open_fd_read_endpoint_stream(fd, target)?;
        use std::io::Read as _;
        let mut buf = Vec::new();
        if file.read_to_end(&mut buf).is_err() && buf.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                "failed to read fd endpoint",
            ));
        }
        Ok(buf)
    }

    /// niubash#529: fd 0's `test -t` verdict (GNU test.c isatty). The
    /// inherited-process-stdin endpoint names the process stdin only while
    /// no virtual input buffer is bound: a pipeline element or redirected
    /// body reads FUNCTION_STDIN — pipe content in GNU terms
    /// (execute_cmd.c execute_pipeline binds the pipe to fd 0) — never the
    /// terminal, whatever the process stdin happens to be.
    // pub(in crate::executor): the jobs refresh (job_builtins.rs)
    // also consults it — job control live on a terminal is one of
    // GNU's state-publication events (rubash#1612).
    pub(in crate::executor) fn stdin_source_is_terminal(&self) -> bool {
        if self.shell_state.env_vars.contains_key(FUNCTION_STDIN) {
            return false;
        }
        crate::fd::is_console_handle(crate::fd::process_std_handle(0))
    }

    /// niubash#529: fd 1's `test -t` verdict. The Stdout endpoint resolves
    /// to the active capture while one is installed — the command
    /// substitution pipe (subst.c:7143 command_substitute: the child's
    /// stdout is the capture pipe, never the caller's fd 1) or a pipeline
    /// stage's staging buffer — and to the process stdout only when no
    /// capture owns it. Judging it by the process stdout answers Y inside
    /// `$( [ -t 1 ] )` on a terminal, where GNU answers N.
    fn stdout_sink_is_terminal(&self) -> bool {
        if self.stdout_capture.is_some() || stdout_capture_active() {
            return false;
        }
        crate::fd::is_console_handle(crate::fd::process_std_handle(1))
    }

    /// GNU test.c: `-t fd` answers isatty(fd) — whether the descriptor's
    /// current target is a terminal. The builtin only receives env_vars,
    /// so mirror the fd table plus the command's own (not yet bound)
    /// redirects into __RUBASH_FD_TERMINAL_<fd> right before it runs.
    /// Rewritten fresh each call so a stale mark can never outlive the
    /// binding it described.
    pub(in crate::executor) fn sync_fd_terminal_marks(&mut self, cmd: Option<&CommandNode>) {
        self.shell_state
            .env_vars
            .retain(|key, _| !key.starts_with(FD_TERMINAL_PREFIX));
        let mut marks: BTreeMap<u32, bool> = BTreeMap::new();
        for (fd, entry) in &self.fd_table.entries {
            if entry.closed {
                continue;
            }
            let read_tty = match &entry.read {
                Some(FdReadEndpoint::File(file)) => crate::fd::is_console_handle(file.handle),
                Some(FdReadEndpoint::InheritedProcessStdin) => self.stdin_source_is_terminal(),
                _ => false,
            };
            let write_tty = match &entry.write {
                Some(FdWriteEndpoint::File(file)) => crate::fd::is_console_handle(file.handle),
                Some(FdWriteEndpoint::Stdout) => self.stdout_sink_is_terminal(),
                Some(FdWriteEndpoint::Stderr) => {
                    crate::fd::is_console_handle(crate::fd::process_std_handle(2))
                }
                _ => false,
            };
            marks.insert(*fd, read_tty || write_tty);
        }
        if let Some(cmd) = cmd {
            // do_redirections would leave the dup'd target live while the
            // builtin runs; the virtual-stdin model never bound it, so
            // judge the redirect's effective endpoint directly.
            if let Some(redirect) = &cmd.redirect_in {
                let fd = redirect.fd.unwrap_or(0);
                let target = self.expand_redirect_target(redirect);
                if is_closed_redirect_target(&target) {
                    marks.insert(fd, false);
                } else if let Some(tty) = self.redirect_target_is_terminal(&target) {
                    marks.insert(fd, tty);
                }
            }
            for redirect in [
                &cmd.redirect_out,
                &cmd.append,
                &cmd.redirect_err,
                &cmd.redirect_err_append,
            ]
            .into_iter()
            .flatten()
            {
                let fd = redirect.fd.unwrap_or(1);
                let target = self.expand_redirect_target(redirect);
                if let Some(tty) = self.redirect_target_is_terminal(&target) {
                    marks.insert(fd, tty);
                }
            }
        }
        for (fd, tty) in marks {
            self.shell_state
                .env_vars
                .insert(fd_terminal_key(fd), if tty { "1" } else { "0" }.to_string());
        }
    }

    /// GNU test.c: a `/dev/fd/N` operand names the shell's OWN descriptor
    /// N (via the magic symlink). Process-substitution and coproc
    /// descriptors are virtual in this executor — stat() on the path
    /// would interrogate the host process's unrelated fd N — so mirror
    /// the pipe-like endpoints into __RUBASH_FD_PIPE_<fd> right before
    /// `test`/`[` runs (rubash#1467; the verdict matrix lives in
    /// builtins/test.rs fd_pipe_test, shared with the [[ ]] path).
    /// Rewritten fresh each call, like the terminal marks.
    pub(in crate::executor) fn sync_fd_pipe_marks(&mut self) {
        self.shell_state
            .env_vars
            .retain(|key, _| !key.starts_with(FD_PIPE_PREFIX));
        // rubash#2042: the file-backed marks answer the same lifecycle
        // (rewritten fresh each call), so they retire with the pipes.
        self.shell_state
            .env_vars
            .retain(|key, _| !key.starts_with(crate::executor::types::FD_FILE_PREFIX));
        for (fd, entry) in &self.fd_table.entries {
            if entry.closed {
                continue;
            }
            let read_pipe = matches!(
                entry.read,
                Some(
                    FdReadEndpoint::ProcessSubstitution(_)
                        | FdReadEndpoint::Text(_)
                        | FdReadEndpoint::CoprocStdout { .. }
                )
            ) || matches!(
                &entry.read,
                Some(FdReadEndpoint::File(file))
                    if crate::fd::is_pipe_handle(file.handle)
            );
            // A File endpoint can also back the slot with a real OS pipe
            // (`exec N< <(...)` stores the spawned child's pipe reader
            // as a File) — classify by the handle, not the variant, so
            // regular files stay unmarked (rubash#1467).
            let write_pipe = matches!(
                entry.write,
                Some(
                    FdWriteEndpoint::ProcessSubstitution { .. }
                        | FdWriteEndpoint::CoprocStdin { .. }
                )
            ) || matches!(
                &entry.write,
                Some(FdWriteEndpoint::File(file))
                    if crate::fd::is_pipe_handle(file.handle)
            );
            if read_pipe || write_pipe {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_PIPE_PREFIX}{fd}"), "1".to_string());
            }
            // rubash#2042: a file-backed descriptor carries the file
            // mark for the `test -r /proc/<pid>/fd/N` face. GNU's
            // sh_eaccess (test.c:553 -> lib/sh/eaccess.c:194) answers
            // -r TRUE for every live fd magic link regardless of the
            // fd's open mode — the class question is liveness, not
            // open mode (uid-1 procfs measurement recorded on
            // FD_FILE_PREFIX). Pipes and virtual endpoints stay on the
            // pipe mark only; a closed fd carries neither, so the
            // operand falls through to the filesystem face and fails
            // like the dangling magic link (ENOENT).
            let read_file = matches!(
                &entry.read,
                Some(FdReadEndpoint::File(file))
                    if !crate::fd::is_pipe_handle(file.handle)
            );
            let write_file = matches!(
                &entry.write,
                Some(FdWriteEndpoint::File(file))
                    if !crate::fd::is_pipe_handle(file.handle)
            );
            if read_file || write_file {
                self.shell_state.env_vars.insert(
                    format!("{}{fd}", crate::executor::types::FD_FILE_PREFIX),
                    "1".to_string(),
                );
            }
        }
    }

    /// rubash#1902: GNU's `/dev/stdin`, `/dev/stdout`, `/dev/stderr` and
    /// `/dev/fd/N` faces answer the fd FACT, never a name constant —
    /// sh_eaccess routes path_is_devfd operands (eaccess.c:63-77) through
    /// sh_stataccess (eaccess.c:116), whose sh_stat (eaccess.c:80) stats
    /// the currently bound descriptor and checks the mode bits of what it
    /// found: fd 0 bound to a writable file makes `test -w /dev/stdin`
    /// true, a 444 file makes it false. The builtin only receives
    /// env_vars, so mirror the fd table right before test/[[ runs —
    /// same channel as the terminal and pipe marks:
    /// - a File-bound fd carries its target path in __RUBASH_FD_TARGET_<fd>
    ///   and every file predicate answers from the referent (the procfs
    ///   symlink semantics);
    /// - every other open fd carries its device class and mode bits in
    ///   __RUBASH_FD_ACCESS_<fd>;
    /// - an entry the shell closed carries an empty value (the
    ///   /proc/self/fd/N ENOENT face). An fd with no entry at all was
    ///   never opened, where the marks are simply not consulted.
    /// Rewritten fresh each call, like the other marks.
    /// rubash#2132: the fd-alias fact of one of the process's own
    /// stdio handles, classified by the handle itself — GNU's
    /// sh_stataccess stats the descriptor the process actually holds
    /// (eaccess.c:116), so an inherited /dev/null is a character
    /// device, an inherited regular file answers from its referent,
    /// and only a real pipe is a pipe. The judgments reuse the fd
    /// layer's handle probes (console / pipe / socket / disk-file
    /// path); on unix the char-device and directory faces resolve
    /// through /proc/self/fd, and anything unclassifiable keeps the
    /// historical pipe default (the common harness ambient).
    fn process_stdio_fact(&self, fd: u32) -> FdFactMark {
        let handle = crate::fd::process_std_handle(fd);
        if crate::fd::is_console_handle(handle) {
            return FdFactMark::Access("crw".to_string());
        }
        if crate::fd::is_pipe_handle(handle) {
            return FdFactMark::Access("prw".to_string());
        }
        if crate::fd::is_socket_handle(handle) {
            return FdFactMark::Access("srw".to_string());
        }
        if let Some(path) = crate::fd::disk_file_path(handle) {
            return FdFactMark::Target(path.to_string_lossy().into_owned());
        }
        #[cfg(unix)]
        {
            if crate::fd::is_char_device_handle(handle) {
                // /dev/null and kin carry the null-class inode
                // (crw-rw-rw-); any other char device answers with
                // the console class's mode shape.
                if let Ok(link) = std::fs::read_link(format!("/proc/self/fd/{fd}")) {
                    let name = link
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if matches!(name.as_str(), "null" | "zero" | "full") {
                        return FdFactMark::Access("nrw".to_string());
                    }
                }
                return FdFactMark::Access("crw".to_string());
            }
            // A directory handed to the process: the referent path
            // answers, exactly like an opened directory bind.
            if let Ok(link) = std::fs::read_link(format!("/proc/self/fd/{fd}")) {
                if link.is_dir() {
                    return FdFactMark::Target(link.to_string_lossy().into_owned());
                }
            }
        }
        #[cfg(windows)]
        {
            if crate::fd::is_char_device_handle(handle) {
                // FILE_TYPE_CHAR beyond the console: the null-class
                // devices (NUL and kin) — a Windows directory handle
                // reports FILE_TYPE_DISK and took the target branch
                // above via GetFinalPathNameByHandleW.
                return FdFactMark::Access("nrw".to_string());
            }
        }
        FdFactMark::Access("prw".to_string())
    }

    pub(in crate::executor) fn sync_fd_alias_facts(&mut self, cmd: Option<&CommandNode>) {
        let redirects = cmd.map(|command| command.redirects.as_slice());
        self.sync_fd_alias_facts_scoped(cmd, redirects);
    }

    /// The sync above, with the evaluating command's redirection list
    /// supplied separately from the command node: `[[ ]]` binds only
    /// its fds 1/2 and evaluates through no CommandNode, so its caller
    /// stashes the list on the executor (rubash#2131). The list drives
    /// the own-redirect overlay at the end: a command's own
    /// redirections are applied by GNU before its builtin runs
    /// (execute_cmd.c + redir.c do_redirections precede the builtin
    /// call), but rubash's builtin paths stage their payloads without
    /// binding fd-table entries, so without the overlay the sync
    /// answers every self-redirected descriptor from the binding the
    /// command superseded.
    pub(in crate::executor) fn sync_fd_alias_facts_scoped(
        &mut self,
        cmd: Option<&CommandNode>,
        redirects: Option<&[crate::parser::Redirect]>,
    ) {
        self.shell_state.env_vars.retain(|key, _| {
            !key.starts_with(FD_TARGET_PREFIX)
                && !key.starts_with(FD_ACCESS_PREFIX)
                && !key.starts_with(FD_STAT_PREFIX)
        });
        for (fd, entry) in &self.fd_table.entries {
            if entry.closed {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_ACCESS_PREFIX}{fd}"), String::new());
                continue;
            }
            // Streaming pipeline tail (rubash#761): the consumer pipe is
            // the stage's descriptor 0 — GNU dup2's it on (execute_cmd.c),
            // and its fifo mode carries owner r+w. The fd table still
            // holds whatever `exec` bound earlier, so it must not answer
            // here; a stage command with its own `< file` re-dup2's first
            // (redir.c) and the table entry IS the truth again.
            if *fd == 0
                && self.pipeline_stdin_stream.is_some()
                && cmd
                    .and_then(|command| command.redirect_in.as_ref())
                    .is_none()
            {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_ACCESS_PREFIX}{fd}"), "prw".to_string());
                continue;
            }
            // The read endpoint wins when both ends are bound: GNU stats
            // one inode (a `<>` pair shares it), and the read side is the
            // one the stdio spellings name first.
            let mut class = 'f';
            let mut can_r = false;
            let mut can_w = false;
            let can_x;
            let mut target: Option<String> = None;
            // A DOS device binding (NUL for /dev/null, CONIN$ for a
            // console stdin) has no stat-able path — the bind may store
            // the device name cwd-joined (a `< /dev/null` File endpoint
            // records `<cwd>\NUL`), so judge the FILE NAME and emit the
            // device class instead of a target the evaluator cannot
            // resolve (metadata() fails on it while open() succeeds
            // through the kernel's NUL magic — the two faces disagreed,
            // which is exactly what the marks must not do).
            let dos_device_class = |path: &std::path::Path| -> Option<char> {
                let name = path.file_name()?;
                if !crate::fd::is_dos_device_path(std::path::Path::new(name)) {
                    return None;
                }
                let upper = name.to_string_lossy().to_ascii_uppercase();
                if matches!(upper.as_str(), "CON" | "CONIN$" | "CONOUT$") {
                    Some('c')
                } else {
                    Some('n')
                }
            };
            // rubash#1902: a File endpoint whose stored path is the
            // `<(source)` carrier spelling is a process-substitution
            // pipe reader by construction —
            // spawn_input_process_substitution_child is the spelling's
            // only producer and its handle is the spawned body's pipe
            // (the same judgment initial_pipeline_input documents for
            // its stage-0 alias fold). The spelling is transport, not
            // a filesystem path: it must never become the fd target
            // (the evaluator would re-enter on it as a path and every
            // predicate would fail). The handle check is the ground
            // truth that the endpoint really is that pipe; a real path
            // (a named fifo included) keeps the target treatment.
            let procsub_pipe = |path: &std::path::Path, handle: crate::fd::HANDLE| -> bool {
                let spelling = path.to_string_lossy();
                crate::fd::is_pipe_handle(handle)
                    && spelling.starts_with("<(")
                    && spelling.ends_with(')')
            };
            match &entry.read {
                Some(FdReadEndpoint::File(file)) => {
                    if let Some(device) = dos_device_class(&file.path) {
                        class = device;
                        can_r = true;
                        can_w = true;
                    } else if procsub_pipe(&file.path, file.handle) {
                        class = 'p';
                        can_r = true;
                        can_w = true;
                    } else if !file.path.as_os_str().is_empty() {
                        target = Some(file.path.to_string_lossy().into_owned());
                    } else if crate::fd::is_pipe_handle(file.handle) {
                        class = 'p';
                        can_r = true;
                        can_w = true;
                    } else {
                        class = 'f';
                        can_r = true;
                    }
                }
                // rubash#2132: the inherited stdin is whatever the
                // parent handed the process — a console, a pipe, a
                // regular file, /dev/null, a directory, a socket —
                // and GNU's fstat answers from THAT inode. Classify
                // the real handle; the old console-or-pipe default
                // called a /dev/null stdin a pipe.
                Some(FdReadEndpoint::InheritedProcessStdin) => match self.process_stdio_fact(0) {
                    FdFactMark::Target(path) => {
                        target = Some(path);
                    }
                    FdFactMark::Access(mark) => {
                        let (fact_class, fact_r, fact_w) = access_mark_parts(&mark);
                        class = fact_class;
                        can_r = fact_r;
                        can_w = fact_w;
                    }
                    _ => {
                        class = 'p';
                        can_r = true;
                        can_w = true;
                    }
                },
                // TextInput pipes (text feeds, process substitution,
                // coproc stdout): fifo prw-r--r--.
                Some(
                    FdReadEndpoint::Text(_)
                    | FdReadEndpoint::ProcessSubstitution(_)
                    | FdReadEndpoint::CoprocStdout { .. },
                ) => {
                    class = 'p';
                    can_r = true;
                    can_w = true;
                }
                // The synthetic /proc/self/cwd bind (rubash#1937): GNU
                // opened the directory O_RDONLY — mode 755.
                Some(FdReadEndpoint::Directory) => {
                    class = 'd';
                    can_r = true;
                    can_w = true;
                }
                None => {}
            }
            match &entry.write {
                Some(FdWriteEndpoint::File(file)) => {
                    if target.is_none() {
                        if let Some(device) = dos_device_class(&file.path) {
                            class = device;
                            can_r = true;
                            can_w = true;
                        } else if procsub_pipe(&file.path, file.handle) {
                            class = 'p';
                            can_w = true;
                        } else if !file.path.as_os_str().is_empty() {
                            target = Some(file.path.to_string_lossy().into_owned());
                        } else if crate::fd::is_pipe_handle(file.handle) {
                            class = 'p';
                            can_w = true;
                        } else {
                            can_w = true;
                        }
                    }
                }
                Some(FdWriteEndpoint::Stdout) => {
                    // rubash#2132: same coarse default as the stdin
                    // arm — a non-terminal sink was called a pipe even
                    // when the process's stdout is a regular file.
                    // A live capture sink IS a pipe in GNU (the
                    // substitution child's fd 1); anything else is the
                    // process's own stdout handle, classified by it.
                    if self.stdout_capture.is_some() || stdout_capture_active() {
                        if class == 'f' {
                            class = 'p';
                        }
                    } else if entry.read.is_none() {
                        match self.process_stdio_fact(1) {
                            FdFactMark::Target(path) => {
                                if target.is_none() {
                                    target = Some(path);
                                }
                            }
                            FdFactMark::Access(mark) => {
                                let (fact_class, fact_r, _) = access_mark_parts(&mark);
                                class = fact_class;
                                can_r = fact_r;
                            }
                            _ => {}
                        }
                    } else if self.stdout_sink_is_terminal() {
                        class = 'c';
                    } else if class == 'f' {
                        class = 'p';
                    }
                    can_w = true;
                }
                Some(FdWriteEndpoint::Stderr) => {
                    // rubash#2132: the process's stderr handle,
                    // classified like the other ambient stdio ends
                    // (the console probe it replaces is the helper's
                    // first judgment already).
                    if entry.read.is_none() {
                        match self.process_stdio_fact(2) {
                            FdFactMark::Target(path) => {
                                if target.is_none() {
                                    target = Some(path);
                                }
                            }
                            FdFactMark::Access(mark) => {
                                let (fact_class, fact_r, _) = access_mark_parts(&mark);
                                class = fact_class;
                                can_r = fact_r;
                            }
                            _ => {}
                        }
                    } else if crate::fd::is_console_handle(crate::fd::process_std_handle(2)) {
                        class = 'c';
                    } else if class == 'f' {
                        class = 'p';
                    }
                    can_w = true;
                }
                Some(
                    FdWriteEndpoint::CoprocStdin { .. }
                    | FdWriteEndpoint::ProcessSubstitution { .. }
                    // rubash#2385: a complementary channel end is a
                    // pipe write end — class 'p', writable.
                    | FdWriteEndpoint::PipeChannel(_),
                ) => {
                    class = 'p';
                    can_w = true;
                }
                // rubash#1898: the bind is symbolic but the underlying
                // inode is the null device, crw-rw-rw-.
                Some(FdWriteEndpoint::FullDevice) => {
                    class = 'n';
                    can_r = true;
                    can_w = true;
                }
                // rubash#2042 (master face met at the #2088 takeover
                // merge): the bind is symbolic but the underlying inode
                // is a 0644-class synthetic /proc regular file — writes
                // fail EINVAL, but the fd's facts are the file's: the
                // generic-file class, readable by inode mode (the same
                // measurement FD_FILE_PREFIX carries). A class the read
                // side already settled (a <> pair shares one inode)
                // stands; only the default class gains the read bit.
                Some(FdWriteEndpoint::ProcContentWrite) => {
                    if class == 'f' {
                        can_r = true;
                    }
                    can_w = true;
                }
                None => {}
            }
            // rubash#3432 (unix): the kernel handle behind this entry,
            // when it has one — the identity/mtime source for the STAT
            // mark, minted beside the TARGET/ACCESS fact so both arms
            // carry it. The read endpoint wins: a `<>` pair shares one
            // inode. A File endpoint's handle is the bound file/pipe
            // itself (a procsub pipe included); CoprocStdout's is the
            // coproc pipe; the inherited-stdin handle is the process's
            // fd 0, and Stdout/Stderr are the process's fds 1/2. Text/
            // ProcessSubstitution snapshots, the synthetic Directory
            // bind, and symbolic write endpoints (FullDevice,
            // ProcContentWrite, PipeChannel) carry no kernel handle of
            // the referent — those keep the literal-stat fallback.
            #[cfg_attr(not(unix), allow(unused_variables))]
            let stat_handle: Option<crate::fd::HANDLE> = match &entry.read {
                Some(FdReadEndpoint::File(file)) => Some(file.handle),
                Some(FdReadEndpoint::CoprocStdout { fd, .. }) => Some(fd.handle),
                Some(FdReadEndpoint::InheritedProcessStdin) => {
                    Some(crate::fd::process_std_handle(0))
                }
                _ => match &entry.write {
                    Some(FdWriteEndpoint::File(file)) => Some(file.handle),
                    Some(FdWriteEndpoint::CoprocStdin { fd, .. }) => Some(fd.handle),
                    Some(FdWriteEndpoint::Stdout) => Some(crate::fd::process_std_handle(1)),
                    Some(FdWriteEndpoint::Stderr) => Some(crate::fd::process_std_handle(2)),
                    _ => None,
                },
            };
            #[cfg_attr(not(unix), allow(unused_variables))]
            let is_procsub_pipe = matches!(
                &entry.read,
                Some(FdReadEndpoint::File(file)) if procsub_pipe(&file.path, file.handle)
            ) || matches!(
                &entry.write,
                Some(FdWriteEndpoint::File(file)) if procsub_pipe(&file.path, file.handle)
            );
            #[cfg(unix)]
            if let Some(handle) = stat_handle {
                if let Some((dev, ino, sec, nsec)) = crate::fd::fd_stat_parts(handle) {
                    // rubash#4103: GNU's fork-based process_substitute
                    // creates consecutive procsub pipes within the same
                    // coarse kernel jiffy, giving them identical mtimes
                    // within the same second. Rubash spawns an external
                    // child per procsub, which crosses jiffy ticks and
                    // creates sub-second nsec differences. Truncate
                    // procsub pipe mtime to whole-second granularity so
                    // same-second procsub pipes compare equal under
                    // `-nt`/`-ot`.
                    let nsec = if is_procsub_pipe { 0 } else { nsec };
                    self.shell_state.env_vars.insert(
                        format!("{FD_STAT_PREFIX}{fd}"),
                        format!("{dev} {ino} {sec} {nsec}"),
                    );
                }
            } else if let Some(FdReadEndpoint::ProcessSubstitution(rc) | FdReadEndpoint::Text(rc)) =
                &entry.read
            {
                let ptr = std::rc::Rc::as_ptr(rc) as usize as u64;
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_STAT_PREFIX}{fd}"), format!("0 {ptr} 0 0"));
            }
            if let Some(target) = target {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_TARGET_PREFIX}{fd}"), target);
                continue;
            }
            can_x = class == 'd';
            let mut value = String::new();
            value.push(class);
            if can_r {
                value.push('r');
            }
            if can_w {
                value.push('w');
            }
            if can_x {
                value.push('x');
            }
            self.shell_state
                .env_vars
                .insert(format!("{FD_ACCESS_PREFIX}{fd}"), value);
        }
        // rubash#2131: two binding shapes install no fd-table row for
        // the loop above to classify. A staged FUNCTION_STDIN mirror
        // (a compound's text-channel rebind) recorded its source's
        // fact in FD0_MIRROR_FACT beside the mirror; state it over
        // the ambient entry it superseded. And the evaluating
        // command's own redirections — applied by GNU before the
        // builtin runs, staged as payloads here without binding —
        // state each redirected descriptor's fact from its winning
        // redirect, over everything above.
        self.apply_fd0_mirror_fact();
        if let Some(redirects) = redirects {
            self.apply_own_redirect_facts(redirects);
        }
        // rubash#1902 (stage face): a pipeline stage whose fd 0 is the
        // staged FUNCTION_STDIN mirror has NO fd-table row — the stage
        // funnels clear the slot so the mirror governs the stage's
        // reads — so the loop above wrote no fd-0 mark and the
        // evaluator would fall through to the shell's own descriptors.
        // The stage entry recorded the binding in FD0_STAGE_PIPE
        // (execute_pipeline_stage / execute_lastpipe_stage, beside the
        // mirror it stands for); turn it into the fd-0 access mark
        // here, in the same `prw` vocabulary as the
        // pipeline_stdin_stream special case above. Two guards, both
        // GNU's ordering (execute_cmd.c:2620 do_piping first, then the
        // element's own do_redirections): an fd-table entry that DID
        // speak for fd 0 (a binding installed inside the stage) wins
        // over the pipe, and a command carrying a descriptor-class
        // fd-0 redirect winner keeps that face's current treatment —
        // its binding is the redirect machinery's to state. Text-class
        // winners (heredoc / here-string) are pipes in GNU and keep
        // the mark.
        let fd0_marked = self
            .shell_state
            .env_vars
            .contains_key(&format!("{FD_TARGET_PREFIX}0"))
            || self
                .shell_state
                .env_vars
                .contains_key(&format!("{FD_ACCESS_PREFIX}0"));
        if !fd0_marked
            && self
                .shell_state
                .env_vars
                .get(FD0_STAGE_PIPE)
                .map(String::as_str)
                == Some("1")
            && !matches!(
                cmd.and_then(fd0_stdin_redirect_winner),
                Some(
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::ReadWrite
                        | crate::parser::RedirectKind::CloseInput
                )
            )
        {
            self.shell_state
                .env_vars
                .insert(format!("{FD_ACCESS_PREFIX}0"), "prw".to_string());
        }
    }

    /// Write one descriptor's fd-alias fact in the sync's mark
    /// vocabulary, superseding whatever mark the descriptor carried:
    /// a target mark and an access mark never coexist (the entries
    /// loop's own shape), and `Closed` is the empty-access tombstone.
    /// `DupOf` copies the source descriptor's marks as they stand at
    /// this point in the sync — GNU's dup2 hands over the source's
    /// open file description (redir.c r_duplicating_input/output) —
    /// and an unmarked source answers as closed.
    fn apply_fd_fact_mark(&mut self, fd: u32, mark: &FdFactMark) {
        self.shell_state
            .env_vars
            .remove(&format!("{FD_TARGET_PREFIX}{fd}"));
        self.shell_state
            .env_vars
            .remove(&format!("{FD_ACCESS_PREFIX}{fd}"));
        // rubash#3432: an overlay supersedes the entry's fact, so a
        // stale STAT mark must not survive it — the Target arm's
        // path fallback re-stats the new referent, and the Access/
        // Closed arms fall back to the literal path. Only DupOf
        // carries the source's STAT forward (below).
        self.shell_state
            .env_vars
            .remove(&format!("{FD_STAT_PREFIX}{fd}"));
        match mark {
            FdFactMark::Target(target) => {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_TARGET_PREFIX}{fd}"), target.clone());
            }
            FdFactMark::Access(access) => {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_ACCESS_PREFIX}{fd}"), access.clone());
            }
            FdFactMark::Closed => {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_ACCESS_PREFIX}{fd}"), String::new());
            }
            FdFactMark::DupOf(source) => {
                if *source == fd {
                    return;
                }
                // rubash#3432: a dup shares the source's open file
                // description (redir.c r_duplicating_input/output), so
                // its fstat identity/mtime travels with it.
                if let Some(stat) = self
                    .shell_state
                    .env_vars
                    .get(&format!("{FD_STAT_PREFIX}{source}"))
                    .cloned()
                {
                    self.shell_state
                        .env_vars
                        .insert(format!("{FD_STAT_PREFIX}{fd}"), stat);
                }
                let source_target = self
                    .shell_state
                    .env_vars
                    .get(&format!("{FD_TARGET_PREFIX}{source}"))
                    .cloned();
                let source_access = self
                    .shell_state
                    .env_vars
                    .get(&format!("{FD_ACCESS_PREFIX}{source}"))
                    .cloned();
                match (source_target, source_access) {
                    (Some(target), _) => {
                        self.shell_state
                            .env_vars
                            .insert(format!("{FD_TARGET_PREFIX}{fd}"), target);
                    }
                    (None, Some(access)) => {
                        self.shell_state
                            .env_vars
                            .insert(format!("{FD_ACCESS_PREFIX}{fd}"), access);
                    }
                    (None, None) => {
                        self.shell_state
                            .env_vars
                            .insert(format!("{FD_ACCESS_PREFIX}{fd}"), String::new());
                    }
                }
            }
            FdFactMark::Unchanged => {}
        }
    }

    /// The fd-alias fact one redirect will have installed once GNU's
    /// do_redirections applies it (redir.c:767-955
    /// do_redirection_internal), judged from the redirect itself with
    /// the same target constructions the bind paths use, so a stated
    /// fact can never disagree with the binding it describes
    /// (rubash#2131). Returns the (descriptor, fact) pairs the
    /// redirect speaks for — two for the `&>` family, whose single
    /// open file description lands on both stdio descriptors
    /// (redir.c:832-838 r_err_and_out).
    fn fd_fact_mark_for_redirect(
        &self,
        redirect: &crate::parser::Redirect,
    ) -> Vec<(u32, FdFactMark)> {
        use crate::parser::RedirectKind;
        let input_side = redirect.is_input_side();
        let fd = redirect.fd.unwrap_or(if input_side { 0 } else { 1 });
        let target = self.expand_redirect_target(redirect);
        let closed = is_closed_redirect_target(&target);
        let mark = match redirect.kind {
            RedirectKind::Unknown => return Vec::new(),
            RedirectKind::CloseInput | RedirectKind::CloseOutput => FdFactMark::Closed,
            RedirectKind::HereDoc | RedirectKind::HereString => {
                // GNU feeds both from a pipe (or a temp file with the
                // pipe's predicates); the binds state `prw` for them.
                FdFactMark::Access("prw".to_string())
            }
            RedirectKind::DuplicateInput => {
                if closed {
                    FdFactMark::Closed
                } else if let Some((source, _)) =
                    super::execution_misc::redirect_target_fd_and_move(&target)
                {
                    FdFactMark::DupOf(source)
                } else if let Some(source) = dev_stdio_redirect_fd(&target) {
                    FdFactMark::DupOf(source)
                } else {
                    FdFactMark::Unchanged
                }
            }
            RedirectKind::DuplicateOutput => {
                if closed {
                    FdFactMark::Closed
                } else if let Some((source, _)) =
                    super::execution_misc::redirect_target_fd_and_move(&target)
                {
                    FdFactMark::DupOf(source)
                } else if let Some(source) = dev_stdio_redirect_fd(&target) {
                    FdFactMark::DupOf(source)
                } else if target.starts_with('&') {
                    FdFactMark::Unchanged
                } else {
                    // `>&word` over a file word is r_err_and_out: the
                    // target is opened, not duplicated.
                    self.fd_fact_mark_for_file_target(&target, false)
                }
            }
            RedirectKind::Input | RedirectKind::ReadWrite => {
                if closed {
                    FdFactMark::Closed
                } else if let Some(source) = dev_stdio_redirect_fd(&target) {
                    FdFactMark::DupOf(source)
                } else {
                    self.fd_fact_mark_for_file_target(&target, true)
                }
            }
            RedirectKind::Output
            | RedirectKind::Append
            | RedirectKind::ClobberOutput
            | RedirectKind::CombinedOutput
            | RedirectKind::CombinedAppend => {
                if closed {
                    FdFactMark::Closed
                } else if let Some(source) = dev_stdio_redirect_fd(&target) {
                    FdFactMark::DupOf(source)
                } else {
                    self.fd_fact_mark_for_file_target(&target, false)
                }
            }
        };
        if matches!(
            redirect.kind,
            RedirectKind::CombinedOutput | RedirectKind::CombinedAppend
        ) && redirect.fd.is_none()
        {
            return vec![(1, mark.clone()), (2, mark)];
        }
        if redirect.kind == RedirectKind::DuplicateOutput
            && redirect.fd.is_none()
            && matches!(mark, FdFactMark::Target(_) | FdFactMark::Access(_))
        {
            // `>&file` with the redirector defaulted: fd 1 takes the
            // open, then fd 2 duplicates it (2>&1 follows the open).
            return vec![(1, mark), (2, FdFactMark::DupOf(1))];
        }
        vec![(fd, mark)]
    }

    /// The fact for a redirect target that names something to OPEN
    /// (never a dup word — the caller resolved those): the device and
    /// synthetic classes the binds themselves special-case, answered
    /// in the same marks, and otherwise the referent path — exactly
    /// what a FileFd bind stores as its endpoint path, which the
    /// evaluator stats (the procfs-symlink semantics).
    fn fd_fact_mark_for_file_target(&self, target: &str, input: bool) -> FdFactMark {
        if is_null_device(target)
            || crate::special_paths::is_zero_device(target)
            || crate::special_paths::is_full_device(target)
            || crate::special_paths::is_random_device(target)
        {
            // /dev/null classifies as a char device (crw-rw-rw-) on
            // every platform; the binds answer zero/full — and the
            // entropy devices (niubash#758) — with the same 'n' inode
            // (the DOS-device judgment, the symbolic FullDevice
            // endpoint, rubash#1898).
            return FdFactMark::Access("nrw".to_string());
        }
        if crate::special_paths::is_net_redirect_target(target) {
            // A connected socket has no class letter in the mark
            // vocabulary; leave the binding's own statement (the
            // #2124 bind's endpoint classification) standing.
            return FdFactMark::Unchanged;
        }
        if input && target.starts_with("<(") {
            return FdFactMark::Access("prw".to_string());
        }
        if !input && target.starts_with(">(") {
            return FdFactMark::Access("pw".to_string());
        }
        if crate::special_paths::synthetic_proc_content(target).is_some()
            || crate::special_paths::is_synthetic_link_path(target)
        {
            // The evaluator answers the spelling from the registry's
            // own facts — the same truth the classified bind serves.
            return FdFactMark::Target(target.to_string());
        }
        let native = if input {
            self.session_path(super::path::windows_operand_file_path(
                shell_path_to_windows(target, &self.shell_state.env_vars),
                &self.shell_state.env_vars,
            ))
        } else {
            self.session_path(crate::executor::path::shell_path_to_windows_for_write(
                target,
                &self.shell_state.env_vars,
            ))
        };
        FdFactMark::Target(native.to_string_lossy().into_owned())
    }

    /// rubash#2131: state each descriptor the evaluating command
    /// redirected from its winning redirect. GNU applies a command's
    /// redirections left to right before the builtin runs, the LAST
    /// redirect naming a descriptor being its binding for the
    /// command's duration; the marks are applied in list order so a
    /// dup copies the fact of the source's own winning redirect, not
    /// its superseded binding.
    fn apply_own_redirect_facts(&mut self, redirects: &[crate::parser::Redirect]) {
        let mut yields: Vec<(u32, FdFactMark)> = Vec::new();
        let mut last_yield: std::collections::HashMap<u32, usize> =
            std::collections::HashMap::new();
        for redirect in redirects {
            if redirect.fd_var.is_some() {
                // A {var} redirect binds whichever descriptor the
                // variable names at runtime; it speaks for no fixed
                // descriptor here.
                continue;
            }
            for (fd, mark) in self.fd_fact_mark_for_redirect(redirect) {
                last_yield.insert(fd, yields.len());
                yields.push((fd, mark));
            }
        }
        for (index, (fd, mark)) in yields.iter().enumerate() {
            if last_yield.get(fd) == Some(&index) {
                self.apply_fd_fact_mark(*fd, mark);
            }
        }
    }

    /// rubash#2131: while a staged FUNCTION_STDIN mirror governs
    /// fd 0, the mirror's source — not the ambient binding it
    /// superseded — is fd 0's fact; the staging site recorded that
    /// fact in FD0_MIRROR_FACT and its guard restores the key with
    /// the mirror, so the key's presence is the scope signal. Two
    /// bindings outrank it: a pipeline stage's own pipe
    /// (FD0_STAGE_PIPE — the stage funnel owns fd 0 then, and the
    /// post-pass below states its mark) and an entry that genuinely
    /// replaced the mirror's channel — the mirror only ever
    /// supersedes the ambient inherited entry or an absent slot, so
    /// any other entry at fd 0 means the mirror is shadowed and the
    /// entry's fact stands.
    fn apply_fd0_mirror_fact(&mut self) {
        let Some(fact) = self.shell_state.env_vars.get(FD0_MIRROR_FACT).cloned() else {
            return;
        };
        if !self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
            || self
                .shell_state
                .env_vars
                .get(FD0_STAGE_PIPE)
                .map(String::as_str)
                == Some("1")
        {
            return;
        }
        if let Some(entry) = self.fd_table.entries.get(&0) {
            let mirror_supersedes =
                !entry.closed && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin));
            if !mirror_supersedes {
                return;
            }
        }
        if let Some(source) = fact.strip_prefix("D:") {
            if source == "0" {
                // A `<&0` mirror serves fd 0's own channel; the
                // entry's fact already states it.
                return;
            }
            if let Ok(source_fd) = source.parse::<u32>() {
                self.apply_fd_fact_mark(0, &FdFactMark::DupOf(source_fd));
                return;
            }
        }
        if let Some(target) = fact.strip_prefix("T:") {
            self.apply_fd_fact_mark(0, &FdFactMark::Target(target.to_string()));
        } else if let Some(access) = fact.strip_prefix("A:") {
            self.apply_fd_fact_mark(0, &FdFactMark::Access(access.to_string()));
        }
    }

    /// rubash#2131: the FD0_MIRROR_FACT value for a binding about to
    /// be staged as FUNCTION_STDIN text (bind_command_fd0_input's
    /// mirror branch, the flat-subshell region feed): the staged
    /// source's own fd-0 fact, judged by the same classifier the
    /// own-redirect overlay uses. None when the staged text is the
    /// ENCLOSING channel's remainder — the node carries no fd-0
    /// winner of its own — so the enclosing binding keeps its fact.
    pub(in crate::executor) fn fd0_mirror_fact_value(&self, cmd: &CommandNode) -> Option<String> {
        match fd0_stdin_redirect_winner_redirect(cmd) {
            Some(redirect) => self
                .fd_fact_mark_for_redirect(redirect)
                .into_iter()
                .find(|(fd, _)| *fd == 0)
                .and_then(|(_, mark)| encode_fd_fact_mark(&mark)),
            None => {
                if cmd.heredoc.is_some() || cmd.here_string.is_some() {
                    Some("A:prw".to_string())
                } else {
                    None
                }
            }
        }
    }

    /// isatty() verdict for an expanded redirect target: `&N` and the
    /// /dev/fd/N aliases consult fd N's bound endpoint; a path is probed
    /// read-only (no create/truncate side effect) and judged by
    /// GetConsoleMode — true for CON, false for NUL and disk files.
    fn redirect_target_is_terminal(&self, target: &str) -> Option<bool> {
        if let Some(source_fd) = redirect_target_fd(target) {
            return Some(match self.fd_table.read_endpoint(source_fd) {
                Some(FdReadEndpoint::File(file)) => crate::fd::is_console_handle(file.handle),
                Some(FdReadEndpoint::InheritedProcessStdin) => self.stdin_source_is_terminal(),
                Some(_) => false,
                None => match self.fd_table.output_endpoint(source_fd) {
                    Some(FdWriteEndpoint::File(file)) => crate::fd::is_console_handle(file.handle),
                    Some(FdWriteEndpoint::Stdout) => self.stdout_sink_is_terminal(),
                    Some(FdWriteEndpoint::Stderr) => {
                        crate::fd::is_console_handle(crate::fd::process_std_handle(2))
                    }
                    _ => false,
                },
            });
        }
        let path = shell_path_to_windows(target, &self.shell_state.env_vars);
        File::open(&path).ok().map(|file| {
            #[cfg(windows)]
            let raw = {
                use std::os::windows::io::AsRawHandle;
                file.as_raw_handle() as crate::fd::HANDLE
            };
            #[cfg(unix)]
            let raw = {
                use std::os::unix::io::AsRawFd;
                file.as_raw_fd() as crate::fd::HANDLE
            };
            crate::fd::is_console_handle(raw)
        })
    }

    /// rubash#1312: measured GNU rule (glibc bash 5.3.20 oracle, script
    /// file under a PTY): with `set -C`, `>` refuses only an existing
    /// REGULAR file — `echo hi >/dev/tty` and `>/dev/null` both succeed.
    /// A raw O_CREAT|O_EXCL open returns EEXIST for Linux device files,
    /// so the refusal must be gated on the target's file type, not on
    /// mere existence. Unix-only gate: the Windows device-name layer
    /// keeps the blanket create_new behavior (see the #519 family).
    #[cfg(unix)]
    pub(in crate::executor) fn noclobber_target_is_device_like(path: &std::path::Path) -> bool {
        std::fs::metadata(path)
            .map(|m| !m.is_file())
            .unwrap_or(false)
    }

    #[cfg(not(unix))]
    pub(in crate::executor) fn noclobber_target_is_device_like(_path: &std::path::Path) -> bool {
        false
    }

    /// G-02: absolutize a host path against the session cwd.
    /// `shell_path_to_windows` deliberately keeps relative spellings
    /// relative; every open performed by the session itself must anchor
    /// them at `ShellState.cwd`, never at the process cwd.
    ///
    /// The empty path is the one exception: it names nothing, and
    /// joining it onto the cwd would resolve it to the cwd directory
    /// itself — the niubash#1243 misresolution (`rm -rf ""` emptied
    /// the cwd through the emulated coreutils funnel). It passes
    /// through unchanged, so every open/stat of it fails ENOENT,
    /// exactly the kernel's answer for "".
    pub(in crate::executor) fn session_path(&self, path: std::path::PathBuf) -> std::path::PathBuf {
        if path.is_absolute() || path.as_os_str().is_empty() {
            path
        } else {
            self.shell_state.cwd.join(path)
        }
    }

    /// The filesystem path for an expanded redirect target. When the
    /// target's expansion carried raw-byte transport, its byte
    /// spelling was recorded at expansion time
    /// (`redirect_target_transport_spellings`): GNU redir.c:298 opens
    /// the name bytes verbatim, so a folded U+009C must reach the disk
    /// as 0x9C, not re-encoded as UTF-8 C2 9C — while a genuine char
    /// in the same name keeps its UTF-8 bytes, which only the
    /// pre-fold spelling knows (rubash#3218). Any target without a
    /// recorded spelling takes the existing shell-name funnel
    /// unchanged, so a genuine non-ASCII name keeps its UTF-8 bytes.
    /// (rubash#3104 p23, rubash#3218)
    pub(in crate::executor) fn redirect_target_filesystem_path(
        &self,
        target: &str,
    ) -> std::path::PathBuf {
        self.redirect_target_filesystem_path_with_intent(
            target,
            crate::executor::path::ShellPathIntent::Read,
        )
    }

    /// Write-intent form of [`Self::redirect_target_filesystem_path`]
    /// for output/creation target resolution: the /etc machine-layer
    /// fallback never applies, so the target lands on the user layer
    /// (niubash#1144).
    pub(in crate::executor) fn redirect_target_filesystem_path_for_write(
        &self,
        target: &str,
    ) -> std::path::PathBuf {
        self.redirect_target_filesystem_path_with_intent(
            target,
            crate::executor::path::ShellPathIntent::Write,
        )
    }

    fn redirect_target_filesystem_path_with_intent(
        &self,
        target: &str,
        intent: crate::executor::path::ShellPathIntent,
    ) -> std::path::PathBuf {
        let normalized = crate::executor::path::shell_path_to_windows_with_intent(
            target,
            &self.shell_state.env_vars,
            intent,
        );
        let spelling = self
            .redirect_target_transport_spellings
            .borrow()
            .get(target)
            .cloned();
        match spelling {
            Some(spelling) => Self::transport_spelling_path(&spelling, &normalized),
            None => normalized,
        }
    }

    /// Node-aware form of [`Self::redirect_target_filesystem_path`]:
    /// the redirect walks hold the node, and two redirects in one
    /// command can fold to the same string with different transport
    /// verdicts — both expansions are recorded before either open
    /// runs — so the node's own recorded spelling is authoritative:
    /// present, it decides; absent, the target takes the plain funnel
    /// and NEVER the string-keyed record, which may belong to a
    /// different redirect that folded to the same string
    /// (rubash#3218 face 2). (rubash#3218)
    pub(in crate::executor) fn redirect_target_filesystem_path_for(
        &self,
        redirect: &crate::parser::Redirect,
        target: &str,
    ) -> std::path::PathBuf {
        let key = Self::redirect_target_memo_key(redirect);
        let spelling = self
            .redirect_target_node_spellings
            .borrow()
            .get(&key)
            .cloned();
        // Only a plain input redirect resolves with read intent;
        // every other kind (output, append, clobber, combined, and
        // <> — which creates) names a write target and must land on
        // the user layer, never in the machine layer (niubash#1144).
        let intent = if redirect.kind == crate::parser::RedirectKind::Input {
            crate::executor::path::ShellPathIntent::Read
        } else {
            crate::executor::path::ShellPathIntent::Write
        };
        let normalized = crate::executor::path::shell_path_to_windows_with_intent(
            target,
            &self.shell_state.env_vars,
            intent,
        );
        match spelling {
            Some(spelling) => Self::transport_spelling_path(&spelling, &normalized),
            None => normalized,
        }
    }

    /// The path for a recorded transport spelling: on unix the
    /// spelling IS the name's byte sequence (GNU redir.c:298 opens
    /// the bytes verbatim); elsewhere the folded-name conversion
    /// stands in, as it did before spellings were recorded.
    fn transport_spelling_path(
        spelling: &[u8],
        #[cfg_attr(unix, allow(unused_variables))] normalized: &std::path::Path,
    ) -> std::path::PathBuf {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            std::path::PathBuf::from(std::ffi::OsStr::from_bytes(spelling))
        }
        #[cfg(not(unix))]
        {
            let _ = spelling;
            crate::executor::path::path_buf_from_folded_name(&normalized.to_string_lossy())
        }
    }

    pub(in crate::executor) fn create_redirect_output(
        &self,
        target: &str,
        clobber: bool,
    ) -> io::Result<crate::fd::RedirectFile> {
        self.create_redirect_output_for(None, target, clobber)
    }

    /// [`Self::create_redirect_output`] with the redirect node, so a
    /// recorded transport spelling is resolved per-node
    /// (rubash#3218).
    pub(in crate::executor) fn create_redirect_output_for(
        &self,
        redirect: Option<&crate::parser::Redirect>,
        target: &str,
        clobber: bool,
    ) -> io::Result<crate::fd::RedirectFile> {
        // rubash#1026: /dev/tcp|udp targets connect a socket (see
        // open_net_redirect); noclobber has no meaning for them.
        if crate::special_paths::is_net_redirect_target(target) {
            return self.open_net_redirect(target);
        }
        if is_null_device(target) {
            return OpenOptions::new()
                .write(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from)
                .map_err(|e| crate::posix_errors::path_error(target, e));
        }
        // rubash#1898: /dev/zero discards writes exactly like the
        // null device; opens route to the same sink. The entropy
        // devices discard writes the same way (niubash#758: into the
        // pool on Linux — observably a sink).
        if crate::special_paths::is_zero_device(target)
            || crate::special_paths::is_random_device(target)
        {
            return OpenOptions::new()
                .write(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from);
        }
        // rubash#1898: /dev/full ACCEPTS the open — GNU fails only
        // the write (ENOSPC). The direct builtin faces route their
        // flush through OutputTarget::FullDevice, which owns the
        // write-error shape; the File returned here serves the
        // probe/bind/external contracts that need the open itself
        // to succeed. rubash#3985: where the platform has the
        // device, that File IS the device (full_device_open) and
        // its writes fail ENOSPC like GNU's; the absorbed-writes
        // sink remains only where no device backs the spelling.
        if crate::special_paths::is_full_device(target) {
            return Self::full_device_open(false, false).map(crate::fd::RedirectFile::from);
        }
        // rubash#1935: synthetic /proc content has no filesystem file
        // behind the mapped path — without this step `> /proc/...`
        // either failed ENOENT or created a phantom enclave file at
        // the literal path. Ask the entry's write class instead: the
        // 0444 class refuses the open EACCES; the 0644 class accepts
        // it and the writes are absorbed (see
        // synthetic_proc_write_sink).
        if let Some(allowed) = crate::special_paths::synthetic_proc_write_allowed(target) {
            if !allowed {
                return Err(crate::posix_errors::path_error(
                    target,
                    io::Error::new(io::ErrorKind::PermissionDenied, "Permission denied"),
                ));
            }
            return Self::synthetic_proc_write_sink(false).map(crate::fd::RedirectFile::from);
        }
        // rubash#1963: an fd-alias spelling is an open of fd N's
        // open file description (redir.c redir_open over the /dev/fd
        // layer), never a filesystem create at the mapped literal
        // path — the literal create made a phantom enclave file for
        // a spelling GNU fails ENOENT when the fd is closed. Closed
        // alias: ENOENT, pre-shaped like the synthetic arm above
        // (this function's callers render the io message verbatim).
        // Open alias: resolve through the endpoint like the append
        // face (open_append_target's FdAlias arm); endpoint shapes
        // that cannot take a handle dup fall back to the null sink —
        // the routing walk owns exact delivery for fds 1/2 through
        // its dup shortcut, and this function's contract is the
        // open itself.
        if let Some(fd) = crate::special_paths::fd_alias_target(target) {
            if !super::redirection::dup_source_fd_open(
                &self.fd_table,
                fd,
                &std::collections::HashMap::new(),
            ) {
                return Err(crate::posix_errors::path_error(
                    target,
                    io::Error::new(io::ErrorKind::NotFound, "No such file or directory"),
                ));
            }
            return match self.open_output_fd_append(target) {
                Ok(file) => Ok(file),
                Err(error) if error.kind() == io::ErrorKind::Unsupported => OpenOptions::new()
                    .write(true)
                    .open(shell_path_to_windows(
                        "/dev/null",
                        &self.shell_state.env_vars,
                    ))
                    .map(crate::fd::RedirectFile::from),
                Err(error) => Err(error),
            };
        }
        let target = self.redirect_output_path_target(target);
        let fs_path = match redirect {
            Some(redirect) => self.redirect_target_filesystem_path_for(redirect, &target),
            None => self.redirect_target_filesystem_path_for_write(&target),
        };
        let path = self.session_path(fs_path.clone());
        if !clobber
            && self.shell_state.env_vars.shell_option_enabled("noclobber")
            && !Self::noclobber_target_is_device_like(&path)
        {
            // rubash#3268: the noclobber create is a shell-process
            // redirect open — same anchor rule as the input face for
            // a relative operand (O_EXCL carries the clobber verdict
            // out of the inode walk itself).
            #[cfg(unix)]
            {
                let fs_operand = fs_path.clone();
                if fs_operand.is_relative() {
                    if let Some(result) = self.open_via_cwd_anchor(
                        &fs_operand,
                        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
                        0o666,
                    ) {
                        return result.map(crate::fd::RedirectFile::from).map_err(|e| {
                            if e.kind() == io::ErrorKind::AlreadyExists {
                                io::Error::new(
                                    io::ErrorKind::AlreadyExists,
                                    format!("{target}: cannot overwrite existing file"),
                                )
                            } else {
                                e
                            }
                        });
                    }
                }
            }
            // GNU wording (bash builtins/common.c): "<target>: cannot
            // overwrite existing file"; the redirect machinery prints the
            // payload after its script/line prefix.
            return OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .map(crate::fd::RedirectFile::from)
                .map_err(|e| {
                    if e.kind() == io::ErrorKind::AlreadyExists {
                        io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            format!("{target}: cannot overwrite existing file"),
                        )
                    } else {
                        e
                    }
                });
        }
        #[cfg(windows)]
        if crate::winuxcmd_fifo::path_is_winuxcmd_fifo(&path) {
            // rubash#1903: a WinuxCmd fifo marker is not a file to
            // create/truncate — the open is the write side of the
            // named-pipe rendezvous. The noclobber refusal above has
            // already had its say (GNU refuses to clobber any existing
            // target, fifos included); reaching here means the open is
            // wanted, and it blocks until a reader arrives, like GNU's
            // O_WRONLY fifo open (redir.c redir_open).
            return crate::winuxcmd_fifo::open_winuxcmd_fifo_write(&path, &|| {
                crate::winuxcmd_fifo::fifo_wait_interrupted(&self.shell_state.env_vars)
            })
            .map(crate::fd::RedirectFile::from)
            .map_err(|e| crate::posix_errors::path_error(&target, e));
        }
        if crate::executor::execution_misc::is_dos_device_path(&path) {
            // niubash#519 family: GNU redir_open's single open() succeeds
            // on a character device because O_TRUNC is a no-op there; the
            // Windows adaptation must not let File::create's
            // truncate-bearing open shape fail the redirect on hosts
            // that reject it for device objects. A DOS device target
            // takes the same plain write open as the append arm
            // (open_redirect_append).
            return OpenOptions::new()
                .write(true)
                .open(path)
                .map(crate::fd::RedirectFile::from)
                .map_err(|e| crate::posix_errors::path_error(&target, e));
        }
        // rubash#3268/#3286: the plain create is a shell-process
        // redirect open — same anchor rule as the input face for a
        // relative operand. This is the BIND open (GNU's single open,
        // redir.c do_redirection_internal): an existing FIFO takes
        // the anchor O_WRONLY openat here, blocking for the reader
        // exactly like GNU's open — O_TRUNC is a no-op on a fifo.
        // The FIFO carve-out lives only in the PROBE faces
        // (probe_output_redirect, the prepared phase, the #1868
        // validation walk), which classify through the anchor's
        // fstatat and validate by faccessat instead of opening
        // (rubash#1820: a probe open would consume the bind's
        // rendezvous).
        #[cfg(unix)]
        {
            let fs_operand = fs_path.clone();
            if fs_operand.is_relative() {
                if let Some(result) = self.open_via_cwd_anchor(
                    &fs_operand,
                    libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC,
                    0o666,
                ) {
                    return result
                        .map(crate::fd::RedirectFile::from)
                        .map_err(|e| crate::posix_errors::path_error(&target, e));
                }
            }
        }
        File::create(path)
            .map(crate::fd::RedirectFile::from)
            .map_err(|e| crate::posix_errors::path_error(&target, e))
    }

    /// [`Self::create_redirect_output_prepared`] with the redirect
    /// node, so the create resolves a recorded transport spelling
    /// per-node (rubash#3218).
    pub(in crate::executor) fn create_redirect_output_prepared_for(
        &self,
        redirect: Option<&crate::parser::Redirect>,
        target: &str,
        clobber: bool,
    ) -> io::Result<crate::fd::RedirectFile> {
        match self.create_redirect_output_prepared_open_for(redirect, target, clobber)? {
            Some(file) => Ok(file),
            // The carve-out stand-ins are all inert — every caller of
            // this wrapper drops the File — so one platform null file
            // serves them all.
            None => Self::inert_prepared_stand_in(),
        }
    }

    /// rubash#3828: the retained twin of
    /// [`Self::create_redirect_output_prepared_for`] — same carve-outs
    /// and the same single create, but answers `Some(File)` with the
    /// REAL opened file so a prepare-phase caller can carry it into
    /// the bind walk (`pending_preopened_redirects`) instead of the
    /// bind re-opening the path. `None` marks the net/FIFO carve-outs,
    /// whose bind performs GNU's single open itself.
    pub(in crate::executor) fn create_redirect_output_prepared_open_for(
        &self,
        redirect: Option<&crate::parser::Redirect>,
        target: &str,
        clobber: bool,
    ) -> io::Result<Option<crate::fd::RedirectFile>> {
        // rubash#1967: on a net target the prepare phase's connect is
        // the same phantom as the FIFO's prepare open below — dropped
        // unused while the bind phase connects again. Validate by
        // resolution; the bind performs GNU's single open.
        if crate::special_paths::is_net_redirect_target(target) {
            self.validate_net_redirect_target(target)
                .map_err(|e| crate::posix_errors::path_error(target, e))?;
            return Ok(None);
        }
        // rubash#1820: on a FIFO the prepare phase's create is a
        // semantic no-op (O_TRUNC/O_CREAT do nothing to a fifo) whose
        // blocking open consumes the rendezvous pairing the bind phase
        // (open_compound_output_redirects) then waits for in vain.
        // Skip the physical open — the bind performs GNU's single
        // open — after the same write-access validation the create's
        // failure would have surfaced. rubash#1903: a WinuxCmd marker
        // is a FIFO for this rule on Windows, with the marker probe
        // standing in for access(2).
        #[cfg(any(unix, windows))]
        {
            let output_target = self.redirect_output_path_target(target);
            // rubash#3372: the FIFO stat resolves the node's own
            // recorded transport spelling, like the create open below
            // (create_redirect_output_for) — a same-string sibling
            // must not steer this entry onto the wrong file.
            let path = self.session_path(match redirect {
                Some(redirect) => {
                    self.redirect_target_filesystem_path_for(redirect, &output_target)
                }
                None => crate::executor::path::shell_path_to_windows_for_write(
                    &output_target,
                    &self.shell_state.env_vars,
                ),
            });
            if redirect_path_is_fifo(&path) {
                if let Some(error) = redirect_fifo_access_error(&path, true) {
                    return Err(crate::posix_errors::path_error(target, error));
                }
                return Ok(None);
            }
        }
        // rubash#3286: the joined-path FIFO check above misses
        // from a deleted cwd (the joined spelling is dead by
        // construction) — the anchor faccessat stands in for the
        // joined-path access check; the bind performs GNU's single
        // open.
        if let Some(verdict) = crate::executor::shell_options::output_fifo_validation_via_anchor(
            self, redirect, target,
        ) {
            verdict.map_err(|e| crate::posix_errors::path_error(target, e))?;
            return Ok(None);
        }
        let file = self.create_redirect_output_for(redirect, target, clobber)?;
        if !clobber && self.shell_state.env_vars.shell_option_enabled("noclobber") {
            self.noclobber_prepared_targets
                .borrow_mut()
                .insert(target.to_string());
        }
        Ok(Some(file))
    }

    /// The inert File the prepared-phase carve-outs (net / FIFO)
    /// substitute for a real open — every caller drops it, so one
    /// platform null device serves all of them.
    fn inert_prepared_stand_in() -> io::Result<crate::fd::RedirectFile> {
        #[cfg(windows)]
        {
            File::open("NUL").map(crate::fd::RedirectFile::from)
        }
        #[cfg(not(windows))]
        {
            File::open("/dev/null").map(crate::fd::RedirectFile::from)
        }
    }

    /// Consume a prepare-phase noclobber record (rubash#1025): true when
    /// `target` was already created by the current compound's prepare
    /// phase, so the bind phase must not run the O_EXCL open again.
    pub(in crate::executor) fn take_noclobber_prepared_target(&self, target: &str) -> bool {
        self.noclobber_prepared_targets.borrow_mut().remove(target)
    }

    /// rubash#3828: record the File an earlier redirect walk already
    /// opened for `cmd.redirects[position]` so the bind walk adopts it
    /// instead of opening the path a second time (GNU do_redirections
    /// opens each entry once — redir.c do_redirection_internal /
    /// redir_open). `target` is the walk's expanded target word; a
    /// consumer adopts only on an exact match.
    pub(in crate::executor) fn store_pending_preopened(
        &self,
        position: usize,
        target: &str,
        file_fd: std::rc::Rc<crate::executor::fd_table::FileFd>,
    ) {
        self.pending_preopened_redirects.borrow_mut().insert(
            position,
            (target.to_string(), file_fd, self.preopened_generation.get()),
        );
    }

    /// rubash#3828: carry a compound prepare phase's opened File into
    /// `pending_preopened_redirects` for the bind walk
    /// (`open_compound_output_redirects_in`), keyed by the mirror
    /// redirect's `cmd.redirects` position. Plain filesystem targets
    /// only — the carve-out classes keep their own bind opens.
    pub(in crate::executor) fn retain_prepared_output_file(
        &self,
        cmd: &crate::parser::CommandNode,
        redirect: &crate::parser::Redirect,
        target: &str,
        file: crate::fd::RedirectFile,
    ) {
        if !matches!(
            crate::special_paths::classify_special_path(target),
            crate::special_paths::SpecialPathClass::Filesystem
        ) {
            return;
        }
        let path = self.session_path(crate::executor::path::shell_path_to_windows_for_write(
            &self.redirect_output_path_target(target),
            &self.shell_state.env_vars,
        ));
        let file_fd = crate::executor::fd_table::FileFd::from_redirect_file(file, path.into());
        let position = self.redirect_list_position(cmd, redirect);
        self.store_pending_preopened(position, target, file_fd);
    }

    /// Consume a pending preopened handle for `position` when its
    /// recorded target matches `target` exactly. A mismatch drops the
    /// stale entry and reports None, so a leftover from an earlier
    /// command can never bind the wrong file.
    pub(in crate::executor) fn take_pending_preopened(
        &self,
        position: usize,
        target: &str,
    ) -> Option<std::rc::Rc<crate::executor::fd_table::FileFd>> {
        let result = match self
            .pending_preopened_redirects
            .borrow_mut()
            .remove(&position)
        {
            Some((recorded, file_fd, _)) if recorded == target => Some(file_fd),
            _ => None,
        };
        result
    }

    /// rubash#3875: advance the pending channel's scoping generation
    /// (see Executor::preopened_generation). Called once per command
    /// dispatch and once per pipeline element routing: handles the
    /// SAME command's earlier walks parked stay adoptable across its
    /// reject gate, and the gate retires everything older.
    pub(in crate::executor) fn advance_preopened_generation(&self) {
        self.preopened_generation
            .set(self.preopened_generation.get().wrapping_add(1));
    }

    /// rubash#4131: retire every pending preopened handle stamped with
    /// `generation` or a later one. execute_command calls this at its
    /// end-of-command boundary for the generation its own dispatch
    /// opened: a handle this command's walks parked that no bind walk
    /// adopted has no further consumer — GNU closes a command's
    /// redirections when the command returns (execute_cmd.c:5606/5693
    /// undo_partial_redirects around the dispatch) — and leaving it
    /// parked keeps the target open into the NEXT command's execution,
    /// so a following pipeline's children spawn while the shell still
    /// holds the file write-open (the reject gate only retires it at
    /// that next command's admission, which is already too late).
    /// Handles stamped by earlier generations are not this command's
    /// to retire: pipeline-stage transfers re-stamp their entries into
    /// the stage subshell under its own older generation, and the
    /// reject gate remains those entries' retirement path.
    pub(in crate::executor) fn retire_preopened_from_generation(&self, generation: u64) {
        self.pending_preopened_redirects
            .borrow_mut()
            .retain(|_, (_, _, parked_generation)| *parked_generation < generation);
    }

    pub(in crate::executor) fn redirect_output_path_target(&self, target: &str) -> String {
        if self.posix_mode_enabled() {
            return target.to_string();
        }

        match pathname_expand_word(
            target,
            &self.shell_state.env_vars,
            &self.shell_state.cwd,
            &self.open_fds(),
        ) {
            PathnameExpansion::Matches(matches) if matches.len() == 1 => matches[0].clone(),
            _ => target.to_string(),
        }
    }

    pub(in crate::executor) fn open_output_fd_append(
        &self,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        let fd = redirect_target_fd(target)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "bad file descriptor"))?;
        if self.fd_table.is_closed(fd) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "bad file descriptor",
            ));
        }
        let endpoint = self
            .fd_table
            .output_endpoint(fd)
            .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "fd is not writable"))?;
        // Handle-backed endpoints duplicate the real kernel object, keeping
        // the shared file offset (POSIX open file description) instead of
        // reopening the path at offset 0.
        if let FdWriteEndpoint::File(file_fd) = endpoint {
            return file_fd.duplicate_redirect_file();
        }
        let path = match endpoint {
            FdWriteEndpoint::ProcessSubstitution { path, .. } => path,
            FdWriteEndpoint::Stdout | FdWriteEndpoint::Stderr => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "stdio file descriptor",
                ));
            }
            FdWriteEndpoint::CoprocStdin { .. } => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "coprocess file descriptor",
                ));
            }
            FdWriteEndpoint::FullDevice => {
                // rubash#1898: an append-dup of a /dev/full binding —
                // GNU's open succeeds and its writes fail ENOSPC.
                // rubash#3985: where the platform has the device, a
                // fresh append open of it reproduces that exactly
                // (the device keeps no offset or state); the
                // absorbed sink remains only where no device backs
                // the spelling (the bound write faces themselves
                // carry the exact ENOSPC shape there).
                return Self::full_device_open(true, false).map(crate::fd::RedirectFile::from);
            }
            FdWriteEndpoint::ProcContentWrite => {
                // rubash#2042: an append-dup of a 0644-class synthetic
                // /proc binding — same deep edge, same absorbed sink;
                // the bound write faces carry the exact EINVAL shape.
                return Self::synthetic_proc_write_sink(true).map(crate::fd::RedirectFile::from);
            }
            FdWriteEndpoint::PipeChannel(_) => {
                // rubash#2385: an append-dup of a complementary
                // channel end — no handle reproduces the in-memory
                // queue, so the append lands on the absorbed sink (a
                // deep edge; the bound write faces themselves append
                // to the queue exactly).
                return Self::synthetic_proc_write_sink(true).map(crate::fd::RedirectFile::from);
            }
            FdWriteEndpoint::File(_) => unreachable!("handled above"),
        };
        if is_null_device(&path.to_string_lossy()) {
            return OpenOptions::new()
                .write(true)
                .append(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from);
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map(crate::fd::RedirectFile::from)
    }

    /// The one append opener every face asks (rubash#1964). GNU
    /// redir.c r_appending_to performs ONE open of the word
    /// (redir.c:702 redir_open, O_WRONLY|O_CREAT|O_APPEND) — for a
    /// /dev/tcp word that open IS the connection, for /dev/fd/N it
    /// resolves through the descriptor, for a synthetic /proc entry
    /// it is the entry's write-class open. The append faces used to
    /// raw-open the mapped literal path instead, so a net target was
    /// unreachable through them (the mapped name is not a file) and
    /// an append probe could fail shapes the real open serves — up
    /// to preempting an external command whose own redirect handling
    /// would have connected. Classify first; only plain filesystem
    /// spellings reach the mapped append open. Errors are raw:
    /// callers apply posix_errors::path_error.
    pub(in crate::executor) fn open_append_target(
        &self,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        self.open_append_target_for(None, target)
    }

    /// [`Self::open_append_target`] with the redirect node: the
    /// filesystem spelling resolves through the node's own recorded
    /// transport spelling, never a string-keyed record another redirect
    /// folded to the same string may own — the create funnel's rule
    /// (`create_redirect_output_for`, rubash#3218) on the append face
    /// (rubash#3372).
    pub(in crate::executor) fn open_append_target_for(
        &self,
        redirect: Option<&crate::parser::Redirect>,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        use crate::special_paths::SpecialPathClass;
        let fs_path = |target: &str| match redirect {
            Some(redirect) => self.redirect_target_filesystem_path_for(redirect, target),
            None => self.redirect_target_filesystem_path_for_write(target),
        };
        match crate::special_paths::classify_special_path(target) {
            SpecialPathClass::NetRedirect => self.open_net_redirect_raw(target),
            SpecialPathClass::NullDevice => OpenOptions::new()
                .write(true)
                .append(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from),
            // rubash#1898: /dev/zero appends discard like the null
            // device; /dev/full appends open the device itself
            // where the platform has it (rubash#3985 — the open
            // succeeds, GNU fails only the write; the direct
            // builtin faces own that shape via OutputTarget).
            SpecialPathClass::ZeroDevice => OpenOptions::new()
                .write(true)
                .append(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from),
            // niubash#758: entropy-device appends discard like the
            // null device — the write side of every random face.
            SpecialPathClass::RandomDevice => OpenOptions::new()
                .write(true)
                .append(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from),
            SpecialPathClass::FullDevice => {
                Self::full_device_open(true, false).map(crate::fd::RedirectFile::from)
            }
            SpecialPathClass::FdAlias(fd) => {
                if !super::redirection::dup_source_fd_open(
                    &self.fd_table,
                    fd,
                    &std::collections::HashMap::new(),
                ) {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "No such file or directory",
                    ));
                }
                // The descriptor is open: the append open resolves
                // through its endpoint. Endpoint shapes that cannot
                // take an append dup (the process stdio family) fall
                // back to the mapped device open, which is the shape
                // those spellings have always taken.
                match self.open_output_fd_append(target) {
                    Ok(file) => Ok(file),
                    Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                        crate::executor::execution_misc::open_redirect_append(
                            &self.session_path(fs_path(target)),
                        )
                        .map(crate::fd::RedirectFile::from)
                    }
                    Err(error) => Err(error),
                }
            }
            SpecialPathClass::SyntheticProc => {
                match crate::special_paths::synthetic_proc_write_allowed(target) {
                    Some(false) => Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "Permission denied",
                    )),
                    Some(true) => {
                        Self::synthetic_proc_write_sink(true).map(crate::fd::RedirectFile::from)
                    }
                    None => crate::executor::execution_misc::open_redirect_append(
                        &self.session_path(fs_path(target)),
                    )
                    .map(crate::fd::RedirectFile::from),
                }
            }
            SpecialPathClass::SyntheticLink => {
                match {
                    let (cwd_forms, root_forms) = self.proc_link_forms();
                    crate::special_paths::synthetic_link_target(
                        target,
                        Some(&cwd_forms),
                        Some(&root_forms),
                    )
                } {
                    Some(link) => crate::executor::execution_misc::open_redirect_append(
                        &std::path::PathBuf::from(&link.native),
                    )
                    .map(crate::fd::RedirectFile::from),
                    None => Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "No such file or directory",
                    )),
                }
            }
            SpecialPathClass::Filesystem => {
                // rubash#3268/#3286: the append open is a shell-process
                // redirect open — same anchor rule as the input and
                // create faces for a relative operand. This is the BIND
                // open (see the create face above): an existing FIFO
                // takes the anchor O_WRONLY|O_APPEND openat here and
                // blocks for the reader like GNU's open; the probe
                // faces classify FIFOs by faccessat instead.
                #[cfg(unix)]
                {
                    let fs_operand = fs_path(target);
                    if fs_operand.is_relative() {
                        if let Some(result) = self.open_via_cwd_anchor(
                            &fs_operand,
                            libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND,
                            0o666,
                        ) {
                            return result.map(crate::fd::RedirectFile::from);
                        }
                    }
                }
                crate::executor::execution_misc::open_redirect_append(
                    &self.session_path(fs_path(target)),
                )
                .map(crate::fd::RedirectFile::from)
            }
        }
    }

    pub(in crate::executor) fn write_output_fd_redirect(
        &mut self,
        target: &str,
        output: &[u8],
    ) -> Result<bool, ExecuteError> {
        let Some(fd) = redirect_target_fd(target) else {
            return Ok(false);
        };
        if self.fd_table.is_closed(fd) {
            return Ok(false);
        }
        let Some(endpoint) = self.fd_table.output_endpoint(fd) else {
            return Ok(false);
        };
        match endpoint {
            // Same dup2 open-file-description semantics as write_fd_endpoint:
            // a write to an fd bound to Stdout/Stderr follows the recorded
            // snapshot binding (capture generation / real stdout,
            // rubash#223), or the live capture when the fd is the alias.
            // The `None` record is the REAL process stdout snapshotted at
            // dup time (redir.c:1170) — it must bypass the active capture,
            // not re-resolve through it (rubash#368).
            FdWriteEndpoint::Stdout => match self.fd_table.stdout_alias_generation.get(&fd) {
                Some(Some(generation)) => {
                    let _ = write_stdout_capture_at_generation(output, *generation);
                }
                Some(None) => {
                    write_real_stdout_uncaptured(output)?;
                }
                None => {
                    if stdout_capture_active() {
                        stdout_capture_write_mapped(output)?;
                    } else if let Some(capture) = &mut self.stdout_capture {
                        capture.write_all(output)?;
                        capture_timing_note_field(output, capture.len());
                    } else {
                        write_stdout_bytes(output)?;
                    }
                }
            },
            FdWriteEndpoint::Stderr => {
                crate::fault_injection::maybe_inject_write_fault(Some(fd))?;
                if let Some(capture) = &mut self.stderr_capture {
                    capture.write_all(output)?;
                } else {
                    write_stderr_bytes(output)?;
                }
            }
            FdWriteEndpoint::CoprocStdin { fd, .. } => {
                crate::fd::write_all(fd.handle, output)?;
            }
            FdWriteEndpoint::File(file_fd) => {
                crate::fd::write_all(file_fd.handle, output)?;
            }
            FdWriteEndpoint::PipeChannel(channel) => {
                // rubash#2385: append at the shared queue's tail; the
                // read cursor is the readers' business, never the
                // writer's (GNU's pipe write has no offset either).
                channel.append(output);
            }
            FdWriteEndpoint::FullDevice => {
                // rubash#1898: every write to a /dev/full binding
                // fails ENOSPC; the payload carries the strerror so
                // the sh_chkwrite rendering is exact on every
                // platform (Windows' error table has no ENOSPC).
                return Err(io::Error::new(io::ErrorKind::Other, "No space left on device").into());
            }
            FdWriteEndpoint::ProcContentWrite => {
                // rubash#2042: every write to a 0644-class synthetic
                // /proc binding fails EINVAL (procfs content without
                // a write handler), same payload contract.
                return Err(io::Error::new(io::ErrorKind::Other, "Invalid argument").into());
            }
            FdWriteEndpoint::ProcessSubstitution { path, .. } => {
                let mut file = OpenOptions::new().create(true).append(true).open(path)?;
                file.write_all(output)?;
            }
        }
        Ok(true)
    }

    pub(in crate::executor) fn output_fd_redirects_to_stdout(&self, target: &str) -> bool {
        if redirect_target_fd(target).map_or(false, |fd| {
            matches!(
                self.fd_table.output_endpoint(fd),
                Some(FdWriteEndpoint::Stdout)
            )
        }) {
            return true;
        }
        false
    }

    /// GNU redir.c opens `/dev/std*`, `/dev/fd/N` and `/proc/self/fd/N`
    /// through the OS fd-alias layer: the kernel resolves the open() to a
    /// dup of fd N's CURRENT open file description
    /// (execution_misc::dev_stdio_redirect_fd; the input side is
    /// niubash#118) — except for a regular-file target, where the
    /// open is a fresh open of the file itself (rubash#2256; the
    /// resolver arm in the function owns that case). For a built-in
    /// writer this means: an explicit fd-table
    /// binding writes through `write_output_fd_redirect`, and an IMPLICIT
    /// std fd (no entry — the shell's own stdout/stderr) writes to that
    /// channel's default stream. Re-opening the alias as a literal Windows
    /// path instead bound the write to the CONOUT$ console device, which
    /// either bypassed the real — possibly redirected or captured — stream
    /// (output vanished under pipes) or failed outright with Permission
    /// denied (rubash#216: `u > /dev/stderr` with a heredoc `cat` body).
    /// Returns None when the target is not an fd alias (caller opens the
    /// path) or the alias refers to a closed/unbound non-std fd (caller's
    /// literal open reports the failure the way GNU's open() would).
    pub(in crate::executor) fn write_dev_stdio_redirect_output(
        &mut self,
        target: &str,
        output: &[u8],
        append: bool,
        clobber: bool,
    ) -> Option<Result<(), ExecuteError>> {
        let fd = redirect_target_fd(target)?;
        if self.fd_table.is_closed(fd) {
            return None;
        }
        // rubash#2256 (wave 2): when the alias layer resolves the
        // target to a regular file, the redirect is an open() of
        // that file — fresh, with the caller's truncate/append
        // mode — not a write through the aliased descriptor's
        // shared description (which landed the bytes at the
        // source's current offset and never truncated: the W5
        // herestring shape `cat <<<"hello" > /dev/fd/6` with
        // `6<>file` overwrote the seed in place instead of
        // replacing it).
        if let Some(path) = self.fd_alias_reopen_path(fd) {
            return Some(
                self.write_fresh_alias_file_output(&path, target, output, append, clobber),
            );
        }
        if self.fd_table.output_endpoint(fd).is_some() {
            return Some(self.write_output_fd_redirect(target, output).map(|_| ()));
        }
        // rubash#2385: a write-mode spelling open of a pipe READ end
        // attaches to the pipe's other end — the complementary
        // resolver mints the write endpoint the descriptor itself
        // lacks, and the bytes land in the read end's stream.
        if let Some(endpoint) = self.fd_alias_complementary_write_endpoint(fd) {
            return Some(match endpoint {
                FdWriteEndpoint::PipeChannel(channel) => {
                    channel.append(output);
                    Ok(())
                }
                FdWriteEndpoint::File(file_fd) => {
                    crate::fd::write_all(file_fd.handle, output).map_err(ExecuteError::from)
                }
                _ => Ok(()),
            });
        }
        match fd {
            1 => Some(self.write_default_stdout(output)),
            2 => Some(self.write_default_stderr(output)),
            _ => None,
        }
    }

    /// The fresh-open write behind `write_dev_stdio_redirect_output`'s
    /// resolver arm: the alias names a regular file, so the write is
    /// an ordinary open of that file — truncate (with the noclobber
    /// O_EXCL refusal under `set -C`, unless the redirect clobbers)
    /// or append per the caller's redirect arm — and the aliased
    /// descriptor's own offset never moves. Errors carry the alias
    /// spelling, exactly as create_redirect_output shapes them.
    fn write_fresh_alias_file_output(
        &mut self,
        path: &std::path::Path,
        target: &str,
        output: &[u8],
        append: bool,
        clobber: bool,
    ) -> Result<(), ExecuteError> {
        use std::io::Write as _;
        let mut options = OpenOptions::new();
        options.write(true);
        if append {
            options.append(true);
        } else if !clobber
            && self.shell_state.env_vars.shell_option_enabled("noclobber")
            && !Self::noclobber_target_is_device_like(path)
        {
            options.create_new(true);
        } else {
            options.create(true).truncate(true);
        }
        let mut file = options.open(path).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{target}: cannot overwrite existing file"),
                )
            } else {
                crate::posix_errors::path_error(target, e)
            }
        })?;
        file.write_all(output)
            .map_err(|e| crate::posix_errors::path_error(target, e))?;
        Ok(())
    }

    /// rubash#2285: the File-returning twin of
    /// [`Self::write_fresh_alias_file_output`]: an output redirect's
    /// alias target resolved to a regular file, so the open is an
    /// ordinary open of that file — truncate (with the noclobber
    /// O_EXCL refusal under `set -C`, unless the redirect clobbers)
    /// or append per the caller's redirect arm — and the aliased
    /// descriptor's own offset never moves. The external faces (the
    /// stdio plan, the legacy stdio arms, the numbered spawn
    /// delivery) need a live handle for the child rather than
    /// buffered bytes. The option ladder mirrors the buffered twin
    /// exactly (the append arm carries no create: the resolved path
    /// names an already-open file). Errors carry the alias spelling,
    /// exactly as create_redirect_output shapes them.
    pub(in crate::executor) fn open_fresh_alias_file(
        &self,
        path: &std::path::Path,
        target: &str,
        append: bool,
        clobber: bool,
    ) -> io::Result<crate::fd::RedirectFile> {
        let mut options = OpenOptions::new();
        options.write(true);
        if append {
            options.append(true);
        } else if !clobber
            && self.shell_state.env_vars.shell_option_enabled("noclobber")
            && !Self::noclobber_target_is_device_like(path)
        {
            options.create_new(true);
        } else {
            options.create(true).truncate(true);
        }
        options
            .open(path)
            .map(crate::fd::RedirectFile::from)
            .map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("{target}: cannot overwrite existing file"),
                    )
                } else {
                    crate::posix_errors::path_error(target, e)
                }
            })
    }

    /// rubash#2329: the positional form of
    /// `open_alias_spelling_fresh_output` — the file the spelling
    /// opens is the one bound AT THE SPELLING'S LIST POSITION
    /// (redir.c:237 do_redirections), so when the command's own
    /// earlier entries bound the aliased fd the in-list binding
    /// decides; the ambient resolver serves only unbound or
    /// ambient-chained aliases.
    pub(in crate::executor) fn open_alias_spelling_fresh_output_positional(
        &self,
        cmd: &CommandNode,
        position: usize,
        target: &str,
        append: bool,
        clobber: bool,
    ) -> Option<io::Result<crate::fd::RedirectFile>> {
        if redirect_target_is_dup_spelling(target) {
            return None;
        }
        let fd = redirect_target_fd(target)?;
        use crate::executor::external_setup::InListBinding;
        let path = match self.in_list_binding(cmd, position, fd) {
            InListBinding::File(path) => path,
            InListBinding::AmbientOf(source_fd) => self.fd_alias_reopen_path(source_fd)?,
            InListBinding::NotBound => self.fd_alias_reopen_path(fd)?,
            InListBinding::Other | InListBinding::Closed => return None,
        };
        Some(self.open_fresh_alias_file(&path, target, append, clobber))
    }

    pub(in crate::executor) fn output_fd_redirects_to_stderr(&self, target: &str) -> bool {
        if redirect_target_fd(target).map_or(false, |fd| {
            matches!(
                self.fd_table.output_endpoint(fd),
                Some(FdWriteEndpoint::Stderr)
            )
        }) {
            return true;
        }
        false
    }

    pub(in crate::executor) fn input_fd_redirects_to_process_stdin(&self, target: &str) -> bool {
        if redirect_target_fd(target).map_or(false, |fd| {
            matches!(
                self.fd_table
                    .entries
                    .get(&fd)
                    .and_then(|entry| entry.read.as_ref()),
                Some(FdReadEndpoint::InheritedProcessStdin)
            )
        }) {
            return true;
        }
        false
    }

    /// Whether a broken pipe met by THIS process is the respawned
    /// fork-child's SIGPIPE death. GNU restores caught signal handlers in
    /// the child but preserves ignored dispositions
    /// (trap.c:1433-1452 reset_or_restore_signal_handlers; process_substitute
    /// calls restore_original_signals at subst.c:6426): a live `trap '' PIPE`
    /// therefore makes the write fail EPIPE instead of killing the child,
    /// while the default disposition dies silently with status 141.
    pub(in crate::executor) fn respawned_child_broken_pipe_dies(&self) -> bool {
        if !crate::executor::init::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        // Die only on the default disposition: `get_trap_action`
        // returns None for an untrapped signal and for one reset on
        // the fork boundary (inherited caught traps arrive reset in
        // the transported table). An ignored disposition (Some(""))
        // and a locally installed handler (Some(non-empty)) both keep
        // the failure a per-command write error.
        crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "SIGPIPE").is_none()
    }

    /// rubash#4445: whether a broken pipe met at an in-process fork
    /// boundary is the forked element's SIGPIPE death rather than a
    /// per-command write failure. The boundary is a fork-copy
    /// executor (`!owns_process_image`: pipeline-stage and comsub
    /// clones) or an emulated-child region on the shared executor
    /// (`emulated_child_depth`). The disposition rule matches the
    /// respawned child above and keys on `get_trap_action`: GNU
    /// resets caught handlers in the forked element, and the reset
    /// bookkeeping (reset_for_subshell_child on clone entry,
    /// mark_inherited_signal_traps_reset at the in-place stage
    /// boundary) makes an inherited caught trap read as None — the
    /// default disposition, which dies. Only dispositions the
    /// element itself holds keep the failure a per-command write
    /// error: an ignored disposition (Some(""), preserved across
    /// the fork) and a locally installed handler (Some(non-empty),
    /// which set_trap un-resets), where GNU surfaces the diagnostic
    /// plus status 1 and dispatches the trap.
    pub(in crate::executor) fn fork_child_broken_pipe_dies(&self) -> bool {
        (!self.owns_process_image || self.emulated_child_depth.get() > 0)
            && crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "SIGPIPE")
                .is_none()
    }

    pub(in crate::executor) fn write_default_stdout(
        &mut self,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        // fd 1's bound endpoint decides the destination (dup2 snapshot
        // semantics): the Stdout arm inside write_fd_endpoint resolves to
        // the active capture or raw stdio, and a `1>&2` binding correctly
        // follows fd 2 instead.
        self.write_fd_endpoint(1, output)?;
        Ok(())
    }

    pub(in crate::executor) fn write_default_stderr(
        &mut self,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        // Same: fd 2 may be bound to Stdout by `2>&1`, so the capture
        // buffers are consulted inside the endpoint arms, not first.
        self.write_fd_endpoint(2, output)?;
        Ok(())
    }

    /// GNU error.c report_error writes diagnostics to fd 2 *as currently
    /// bound by the shell's redirections* — an enclosing subshell/group
    /// redirect or `2>&1` dup2 has already moved fd 2 before the expansion
    /// runs, so `( eval 'bad ${}' ) 2>/dev/null` silences the message.
    /// Expansion diagnostics raised from `&self` deep-expansion methods
    /// cannot use write_fd_endpoint (its capture arms need &mut), so this
    /// mirrors its fd-2 dispatch with interior-immutable writes only: the
    /// fd table's endpoint decides between drop (closed), the bound file,
    /// fd 1's destination (`2>&1`), and the process stderr. Raw `eprintln!`
    /// at those call sites bypassed every enclosing redirect (rubash#167).
    pub(in crate::executor) fn write_diagnostic_fd2(&self, output: &[u8]) {
        // A concurrent-pipeline admission expansion is speculative: GNU's
        // one real element expansion happens later, so diagnostics raised
        // while classifying the stage must not print early or twice.
        if super::pipeline_exec::speculative_expansion_active() {
            return;
        }
        if self.fd_table.is_closed(2) {
            return;
        }
        let Some(endpoint) = self.fd_table.output_endpoint(2) else {
            return;
        };
        let result = match endpoint {
            // fd 2 bound to fd 1's object by `2>&1` carries the same dup2
            // snapshot contract as write_fd_endpoint (redir.c:1170): the
            // recorded capture generation when the dup ran inside a
            // capture, the REAL process stdout when it ran outside one
            // (rubash#368 — `exec 2>&1; v=$(${x?boom})` reports boom on
            // the real stdout, outside the substitution), and only a
            // record-less marker the live capture-first resolution.
            FdWriteEndpoint::Stdout => match self.fd_table.stdout_alias_generation.get(&2) {
                Some(Some(generation)) => write_stdout_capture_at_generation(output, *generation),
                Some(None) => write_real_stdout_uncaptured(output),
                None => write_global_stdout(output),
            },
            FdWriteEndpoint::Stderr => write_stderr_bytes(output),
            // A stderr fd bound to a coprocess input or process-substitution
            // path is not a diagnostics destination; report on the terminal
            // stream like GNU's stderr fallback.
            FdWriteEndpoint::CoprocStdin { .. } | FdWriteEndpoint::ProcessSubstitution { .. } => {
                write_stderr_bytes(output)
            }
            // rubash#1898: fd 2 bound to /dev/full — the diagnostic
            // write fails ENOSPC and is lost, exactly GNU's outcome
            // for a failing builtin_error write.
            FdWriteEndpoint::FullDevice => Ok(()),
            // rubash#2042: fd 2 bound to a 0644-class synthetic /proc
            // entry — the diagnostic write fails EINVAL and is lost,
            // the same GNU outcome for the failing stderr write.
            FdWriteEndpoint::ProcContentWrite => Ok(()),
            // rubash#2385: fd 2 dup'd onto a complementary channel
            // end — the diagnostic appends to the queue like any
            // other write through the endpoint.
            FdWriteEndpoint::PipeChannel(channel) => {
                channel.append(output);
                Ok(())
            }
            FdWriteEndpoint::File(file_fd) => crate::fd::write_all(file_fd.handle, output),
        };
        let _ = result;
    }

    pub(in crate::executor) fn has_output_fd_target(&self, target: &str) -> bool {
        redirect_target_fd(target).is_some_and(|fd| {
            !self.fd_table.is_closed(fd) && self.fd_table.output_endpoint(fd).is_some()
        })
    }

    pub(in crate::executor) fn write_fd_endpoint(
        &mut self,
        fd: u32,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        if self.fd_table.is_closed(fd) {
            return Ok(());
        }
        let Some(endpoint) = self.fd_table.output_endpoint(fd) else {
            return Ok(());
        };
        match endpoint {
            // GNU dup2 (`2>&1`) copies the open file description: a write to
            // an fd bound to Stdout must land wherever fd 1 currently goes —
            // the active stdout capture/pipe — not the raw process stdout.
            // An fd whose marker was dup'd from fd 1 earlier holds a
            // snapshot: that capture generation's buffer, or the real
            // process stdout when it was bound outside any capture — never
            // a nested capture that later owns fd 1 (rubash#223). The
            // `None` record therefore writes the REAL process stdout
            // directly: routing it through write_stdout_bytes would
            // re-resolve against the active command-substitution capture
            // and swallow bytes that GNU sends outside the substitution
            // (rubash#368: `exec 3>&1; v=$(echo x >&3)` prints x outside).
            FdWriteEndpoint::Stdout => {
                crate::fault_injection::maybe_inject_write_fault(Some(fd))?;
                // niubash#345: while a shell-side pipeline producer's capture
                // frame is active, its fd-1 writes stream into the next
                // stage's OS pipe instead of any in-memory capture. This must
                // win over the thread-local capture the compound-stage
                // boundary installs, or an unbounded `while`/`for` writer
                // would buffer forever. A broken pipe (the downstream consumer
                // exited) surfaces as a SIGPIPE-shaped termination of the
                // producing stage. Nested frames carry `None`, so an inner
                // pipeline's stage bodies keep capturing.
                if fd == 1 {
                    if let Some(stream) = active_capture_stream() {
                        return write_pipeline_stream(stream, output);
                    }
                }
                match self.fd_table.stdout_alias_generation.get(&fd) {
                    Some(Some(generation)) => {
                        let _ = crate::executor::shell_options::write_stdout_capture_at_generation(
                            output,
                            *generation,
                        );
                    }
                    Some(None) => {
                        write_real_stdout_uncaptured(output)?;
                    }
                    None => {
                        if stdout_capture_active() {
                            stdout_capture_write_mapped(output)?;
                        } else if let Some(capture) = &mut self.stdout_capture {
                            // rubash#4445: the field capture obeys the
                            // frame's dead-pipe budget like the
                            // thread-local one.
                            let take = stdout_capture_budget_take(output.len());
                            capture.extend_from_slice(&output[..take]);
                            capture_timing_note_field(&output[..take], capture.len());
                            if take < output.len() {
                                return Err(dead_pipe_error().into());
                            }
                        } else {
                            write_stdout_bytes(output)?;
                        }
                    }
                }
            }
            FdWriteEndpoint::Stderr => {
                crate::fault_injection::maybe_inject_write_fault(Some(fd))?;
                if let Some(capture) = &mut self.stderr_capture {
                    capture.write_all(output)?;
                } else {
                    write_stderr_bytes(output)?;
                }
            }
            FdWriteEndpoint::CoprocStdin { fd, .. } => {
                crate::fd::write_all(fd.handle, output).map_err(|_| {
                    io::Error::new(io::ErrorKind::BrokenPipe, "coprocess input is closed")
                })?;
            }
            FdWriteEndpoint::File(file_fd) => {
                crate::fd::write_all(file_fd.handle, output)?;
            }
            FdWriteEndpoint::FullDevice => {
                // rubash#1898: every write to a /dev/full binding
                // fails ENOSPC; the payload carries the strerror so
                // the sh_chkwrite rendering is exact on every
                // platform (Windows' error table has no ENOSPC).
                return Err(io::Error::new(io::ErrorKind::Other, "No space left on device").into());
            }
            FdWriteEndpoint::ProcContentWrite => {
                // rubash#2042: every write to a 0644-class synthetic
                // /proc binding fails EINVAL (procfs content without
                // a write handler), same payload contract.
                return Err(io::Error::new(io::ErrorKind::Other, "Invalid argument").into());
            }
            FdWriteEndpoint::ProcessSubstitution { path, .. } => {
                let mut file = OpenOptions::new().create(true).append(true).open(path)?;
                file.write_all(output)?;
            }
            FdWriteEndpoint::PipeChannel(channel) => {
                // rubash#2385: append at the shared queue's tail; the
                // read cursor is the readers' business, never the
                // writer's (GNU's pipe write has no offset either).
                channel.append(output);
            }
        }
        Ok(())
    }

    pub(in crate::executor) fn apply_simple_set_flags(&mut self, args: &[String]) -> bool {
        if args.is_empty() {
            return false;
        }

        // GNU set.def:671-691 validates every flag word (internal_getopt
        // pre-scan) before applying any flag: `set -e -Z` reports the error
        // with errexit untouched. Bail BEFORE applying anything when any
        // word is not a pure supported-short-flag word, so the slow path
        // (set_with_io, which reproduces the pre-scan) reports the failure
        // with nothing applied (rubash#358).
        for arg in args {
            let Some(_prefix) = arg.chars().next().filter(|ch| matches!(ch, '-' | '+')) else {
                return false;
            };
            let flags = &arg[1..];
            if flags.is_empty()
                || flags
                    .chars()
                    .any(|flag| !self.is_supported_short_set_flag(flag))
            {
                return false;
            }
        }

        for arg in args {
            let prefix = arg.chars().next().expect("validated above");
            let enabled = prefix == '-';
            for flag in arg[1..].chars() {
                crate::builtins::set::apply_short_set_flag(
                    &mut self.shell_state.env_vars,
                    flag,
                    enabled,
                );
            }
        }

        true
    }

    pub(in crate::executor) fn apply_set_positional_operands(&mut self, args: &[String]) -> bool {
        if args.is_empty() {
            return false;
        }

        let mut flag_updates = Vec::new();
        let mut index = 0;
        while index < args.len() {
            let arg = &args[index];
            if arg == "--" {
                self.apply_set_flag_updates(&flag_updates);
                self.shell_state.dollar_vars_changed_by_set = true;
                self.set_positional_params(args[index + 1..].to_vec());
                return true;
            }

            if arg == "-" {
                self.apply_set_flag_updates(&flag_updates);
                crate::builtins::set::set_shell_option(
                    &mut self.shell_state.env_vars,
                    "xtrace",
                    false,
                );
                if index + 1 < args.len() {
                    self.shell_state.dollar_vars_changed_by_set = true;
                    self.set_positional_params(args[index + 1..].to_vec());
                }
                return true;
            }

            let Some(prefix) = arg.chars().next().filter(|ch| matches!(ch, '-' | '+')) else {
                self.apply_set_flag_updates(&flag_updates);
                self.shell_state.dollar_vars_changed_by_set = true;
                self.set_positional_params(args[index..].to_vec());
                return true;
            };

            let flags = &arg[1..];
            if flags.is_empty() {
                self.apply_set_flag_updates(&flag_updates);
                self.shell_state.dollar_vars_changed_by_set = true;
                self.set_positional_params(args[index + 1..].to_vec());
                return true;
            }

            if flags == "o" {
                let Some(option_name) = args.get(index + 1) else {
                    return false;
                };
                if !crate::builtins::set::is_shell_option(option_name) {
                    return false;
                }
                // GNU flags.c change_flag (flags.c:227-235) refuses
                // "set +o restricted" in a restricted shell with FLAG_ERROR,
                // and set.def:493-497 turns that into sh_invalidoptname
                // ("invalid option name", EX_USAGE) without changing the
                // restriction. Bail to the full set parser so the refusal is
                // reported instead of being silently applied here.
                if option_name == "restricted"
                    && prefix == '+'
                    && crate::builtins::set::shell_option_enabled(
                        &self.shell_state.env_vars,
                        "restricted",
                    )
                {
                    return false;
                }
                let enabled = prefix == '-';
                crate::builtins::set::set_shell_option(
                    &mut self.shell_state.env_vars,
                    option_name,
                    enabled,
                );
                if option_name == "history" && enabled {
                    // builtins/set.def:210 routes the `history` option through
                    // bash_set_history; the FLAG_ON arm re-arms recording and
                    // loads $HISTFILE when nothing has been recorded this
                    // session (niubash#660 resume semantics).
                    self.reload_history_file_on_rearm();
                }
                if enabled && (option_name == "vi" || option_name == "emacs") {
                    // builtins/set.def:200,235: the vi/emacs entries'
                    // setter IS set_edit_mode (set.def:424-447) — a
                    // FLAG_ON runs rl_variable_bind("editing-mode",
                    // name), and sv_editmode (lib/readline/bind.c:
                    // 2092-2110) moves the one current-keymap cell
                    // (_rl_keymap) the bind builtin reads
                    // (bind.def:205-216). Every -o write funnels
                    // through set_minus_o_option (set.def:476-491) into
                    // that setter, so the bind belongs at this
                    // application site too: when this path completes
                    // the command, execute_set never runs; when it
                    // bails after applying, the slow path replays the
                    // writes set_with_io reports (rubash#2448) and the
                    // registry write is idempotent, so both doors land
                    // the same bind (rubash#2386).
                    self.bind_registry()
                        .borrow_mut()
                        .set_readline_variable("editing-mode", option_name);
                }
                if option_name == "ignoreeof" {
                    // set.def:388-399 set_ignoreeof binds/unbinds IGNOREEOF —
                    // mirror the env write into the typed owner expansion
                    // reads first.
                    if enabled {
                        let _ = self
                            .shell_state
                            .variables
                            .set_scalar("IGNOREEOF", "10".to_string());
                    } else {
                        self.shell_state.variables.remove("IGNOREEOF");
                    }
                }
                // The posix derived-option walk (set_posix_mode ->
                // posix_initialize) lives in set::set_shell_option, the
                // single funnel every posix setter uses.
                index += 2;
                continue;
            }

            if flags
                .chars()
                .any(|flag| !self.is_supported_short_set_flag(flag))
            {
                return false;
            }

            flag_updates.push((prefix, flags.to_string()));
            index += 1;
        }

        false
    }

    pub(in crate::executor) fn apply_set_flag_updates(&mut self, flag_updates: &[(char, String)]) {
        for (prefix, flags) in flag_updates {
            let enabled = *prefix == '-';
            for flag in flags.chars() {
                crate::builtins::set::apply_short_set_flag(
                    &mut self.shell_state.env_vars,
                    flag,
                    enabled,
                );
            }
        }
    }

    pub(in crate::executor) fn is_supported_short_set_flag(&self, flag: char) -> bool {
        matches!(flag, 'e' | 'x' | 'u' | 'C' | 'f' | 'n') || short_set_flag_option(flag).is_some()
    }

    pub(in crate::executor) fn expand_case_word(&mut self, word: &str) -> String {
        // rubash#3045: a `${var=word}` assignment is a side effect of the
        // expansion wherever it occurs (GNU subst.c:9777
        // parameter_brace_expand -> subst.c:10346 `case '='` ->
        // subst.c:7966 parameter_brace_expand_rhs -> bind_variable; the
        // case subject reaches that path via execute_cmd.c:3686
        // expand_word_leave_quoted). The bind lives in the `&mut` apply
        // pass below, not in the `&self` value render that follows — run
        // it here, mirroring expand_command_word (command_prepare.rs),
        // under the same one-word cross-pass scope so the applied-value
        // memo and the rubash#1169 freeze key exactly as they do for a
        // plain argument. Without this the subject renders correctly
        // while the assignment is silently lost.
        let _xpass = crate::executor::expand_braced_indices::SubXpassFrame::new();
        let _wctx = crate::executor::expand_braced_indices::WordCtxGuard::new(
            crate::executor::expand_braced_indices::next_word_ctx(),
        );
        self.apply_parameter_assignment_expansions_in_word(word);
        // rubash#4007: no post-expansion `<(`/`>(` rescan here. GNU
        // expand_word_internal (subst.c:11365-11391) recognizes process
        // substitution only while scanning the parser WORD, never inside
        // an expansion result — text a variable's value contributes is
        // data. The case word's own source-level substitutions are
        // already materialized by execute_case_command from the parser's
        // quote-aware scan (word_metadata.process_substitutions) before
        // this runs; re-scanning the cooked output executed
        // `v='x >(touch PWNED) y'; case "$v" in ...` and materialized
        // source-quoted `"<(...)"` spans.
        if let Some(value) = tilde_expand::expand_word_prefix(word, &self.shell_state.env_vars) {
            value
        } else {
            self.expand_word(word)
        }
    }

    /// Fingerprint of a FUNCTION_STDIN buffer so a deferred command-
    /// substitution cursor write-back can verify it still applies to the
    /// buffer it was recorded against.
    pub(in crate::executor) fn function_stdin_fingerprint(text: &str) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        hasher.finish()
    }

    /// Apply a deferred command-substitution stdin consumption: the comsub
    /// child ran on `&self` and could not write env back, so the next
    /// `&mut` consumer folds the child's cursor into FUNCTION_STDIN_OFFSET
    /// (GNU subst.c:7143 — the forked body shares fd 0).
    pub(in crate::executor) fn apply_comsub_stdin_writeback(&mut self) {
        let Some((offset, fingerprint)) = self.comsub_stdin_writeback.take() else {
            return;
        };
        let same_buffer = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN)
            .map(|text| Self::function_stdin_fingerprint(text) == fingerprint)
            .unwrap_or(false);
        if same_buffer {
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), offset.to_string());
        }
    }

    /// GNU builtins/read.def: `read` and an external command in the same
    /// `{ ...; }` group share one fd 0 cursor — after `read -d '|'` stops at
    /// the delimiter, `cat` sees only the remainder. FUNCTION_STDIN keeps a
    /// FUNCTION_STDIN_OFFSET cursor for shell reads; feeding a child process
    /// must hand over only the unread tail.
    ///
    /// rubash#2111: PRESENCE of the mirror is the binding, not non-emptiness.
    /// Every staging site inserts the pair only to bind a stage's / call's
    /// fd 0 (and the live-handle faces — streaming tail, live stage 0 —
    /// REMOVE it, rubash#761/#1873), so a present-but-empty mirror is a
    /// bound input at EOF, never an unbound fd 0. GNU execute_cmd.c
    /// execute_pipeline + do_piping (execute_cmd.c:6373) replaces every
    /// element's fd 0 with the inter-stage pipe; an element whose producer
    /// wrote nothing reads EOF from that pipe, not the shell's own stdin.
    /// Judging by emptiness let empty-payload stages fall through to the
    /// inherited process handle (the INHERIT_PROCESS_STDIN arms, the
    /// comsub / function-call / exec-image stdin ladders): `true | command
    /// cat` with the shell's stdin on a file printed the file, and on a
    /// terminal it blocked. This is the FUNCTION_STDIN twin of rubash#2103,
    /// which applied the same presence ruling to fd-table slot 0; the one
    /// consumer that had already patched around the emptiness judge
    /// (read_inherited_process_stdin_to_string, rubash#436) states this
    /// invariant verbatim.
    pub(in crate::executor) fn function_stdin_remaining(&self) -> Option<String> {
        let input = self.shell_state.env_vars.get(FUNCTION_STDIN)?;
        let offset = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0)
            .min(input.len());
        Some(input[offset..].to_string())
    }

    /// rubash#1651: the winning fd-0 stdin body for a coproc child,
    /// if the winning redirect is memory-backed (here-string or
    /// heredoc). Same ordering as stdin_string_for_command_mut
    /// (GNU redir.c do_redirections: the last fd-0 input redirect
    /// wins); file and dup winners return None so their existing
    /// paths stay untouched. The mut variant matters: its
    /// here-string expansion strips quotes segment-wise
    /// (expand_here_string_mut), while the read-only fallback
    /// leaves them (`coproc cat <<< "hello"` fed `"hello"`
    /// with quotes). For a well-formed body the mut variant
    /// returns from the body branches before its FUNCTION_STDIN
    /// drain tail, so the drain never fires here.
    pub(crate) fn coproc_stdin_body(&mut self, cmd: &CommandNode) -> Option<String> {
        match fd0_stdin_redirect_winner(cmd) {
            Some(crate::parser::RedirectKind::HereDoc)
            | Some(crate::parser::RedirectKind::HereString) => {
                self.stdin_string_for_command_mut(cmd)
            }
            _ => None,
        }
    }

    pub(in crate::executor) fn stdin_string_for_command_mut(
        &mut self,
        cmd: &CommandNode,
    ) -> Option<String> {
        // rubash#2238: a pull that resolves the carrier redirect
        // apply_default_external_stdin_file rewrote for a pending
        // stdin fold is an in-process consumer taking the endpoint's
        // text through the pull — mark the fold so its settle applies
        // this face's pull-and-drain accounting instead of the
        // measured one (the spawn that would have measured it never
        // happens on that path).
        if let Some(fold) = self.pending_stdin_fold.as_mut() {
            if let Some(target) = fold.target.as_deref() {
                if cmd.redirect_in.as_ref().is_some_and(|redirect| {
                    redirect.fd.unwrap_or(0) == 0 && redirect.target == target
                }) {
                    fold.pulled = true;
                }
            }
        }
        self.apply_comsub_stdin_writeback();
        // fd-0 stdin source: GNU redir.c do_redirections applies
        // redirections left to right, so the LAST fd-0 input redirect in
        // cmd.redirects decides — `<<`, `0<<`, `<<<`, `0<<<`, `< file` and
        // `<&N` all compete for fd 0 (`cat <<A 0<<B` reads B's body, `cat
        // <<A <file` reads the file). When no ordered redirect info exists
        // (synthesized commands), fall back to the legacy field checks.
        let last_fd0 = fd0_stdin_redirect_winner(cmd);
        let stdin_body_kind = match last_fd0 {
            Some(kind) => match kind {
                crate::parser::RedirectKind::HereDoc => Some(crate::parser::RedirectKind::HereDoc),
                crate::parser::RedirectKind::HereString => {
                    Some(crate::parser::RedirectKind::HereString)
                }
                // A later `<`/`<&`/`<>`/`<&-` outranks the stdin bodies.
                _ => return self.stdin_string_for_command(cmd),
            },
            None if cmd.heredoc.is_some()
                || cmd.here_string.is_some()
                || cmd.heredoc_redirects.iter().any(|r| r.fd == Some(0)) =>
            {
                None
            }
            None => None,
        };
        let wants_here_string = stdin_body_kind == Some(crate::parser::RedirectKind::HereString)
            || (stdin_body_kind.is_none()
                && cmd.heredoc.is_none()
                && !cmd.heredoc_redirects.iter().any(|r| {
                    !r.here_string && r.fd_var.is_none() && (r.fd.is_none() || r.fd == Some(0))
                }));
        if !wants_here_string {
            if let Some(redirect) = cmd.heredoc_redirects.iter().rev().find(|redirect| {
                // rubash#3894: a `{var}<<` twin binds an allocated fd,
                // never fd 0 — it is not an fd-0 stdin body.
                !redirect.here_string
                    && redirect.fd_var.is_none()
                    && (redirect.fd.is_none() || redirect.fd == Some(0))
            }) {
                if redirect.body_carrier.is_some() {
                    return Some(self.expand_heredoc_body_mut_from_carrier(&redirect.body_carrier));
                }
                if let Some(body) = redirect.body.clone() {
                    return Some(self.expand_heredoc_body_mut(&body));
                }
            }
            if cmd.heredoc_body.is_some() {
                return Some(self.expand_heredoc_body_mut_from_carrier(&cmd.heredoc_body));
            }
            if let Some(body) = cmd.heredoc.clone() {
                return Some(self.expand_heredoc_body_mut(&body));
            }
        }
        // Here-string content already had quote removal applied by the parser
        // (single quotes stripped); a literal " that lived inside them is now
        // bare data. Expand only substitutions with quotes-as-data semantics so
        // that literal survives (cat <<< 'double"quote' => double"quote).
        // Numbered `0<<<` carries its word in heredoc_redirects instead.
        if stdin_body_kind != Some(crate::parser::RedirectKind::HereDoc) && cmd.heredoc.is_none()
            || wants_here_string
        {
            if let Some(redirect) = cmd
                .heredoc_redirects
                .iter()
                .rev()
                .find(|redirect| redirect.here_string && redirect.fd == Some(0))
            {
                if redirect.body_carrier.is_some() {
                    let mut input =
                        self.expand_here_string_mut_from_carrier(&redirect.body_carrier);
                    input.push('\n');
                    return Some(input);
                }
                if let Some(body) = redirect.body.clone() {
                    if let Some(word) =
                        body.strip_prefix(crate::executor::markers::STORAGE_WORD_PREFIX)
                    {
                        // rubash#1965: a STORAGE_WORD_PREFIX here-string body
                        // is already-decoded text whose $'...' blanks carry
                        // the ANSI_C_IFS_GUARD carrier. The canonical funnel
                        // (expand_stored_here_string_word, the
                        // expand_heredoc_redirect_text ladder) strips the
                        // guard at this value boundary; decoding/expanding
                        // here without the strip leaked U+E401 into the
                        // delivered stream on the pipeline staging route.
                        // Route through the funnel function itself.
                        let mut input = self.expand_stored_here_string_word(word);
                        input.push('\n');
                        return Some(input);
                    }
                    return Some(self.expand_heredoc_body_mut(&body));
                }
            }
            if cmd.here_string_carrier.is_some() {
                let mut input = self.expand_here_string_mut_from_carrier(&cmd.here_string_carrier);
                input.push('\n');
                return Some(input);
            }
            if let Some(word) = cmd.here_string.clone() {
                let decoded = decode_ansi_c_quoted_word(&word);
                let mut input = decoded.unwrap_or_else(|| self.expand_here_string_mut(&word));
                input.push('\n');
                return Some(input);
            }
        }
        let function_stdin_is_source = self.function_stdin_is_command_source(cmd);
        let result = self.stdin_string_for_command(cmd);
        if result.is_some() && function_stdin_is_source {
            // The child drains the stream from the cursor onward; GNU's
            // shared fd 0 means a subsequent `read` sees EOF.
            let end = self
                .shell_state
                .env_vars
                .get(FUNCTION_STDIN)
                .map(|input| input.len())
                .unwrap_or(0);
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), end.to_string());
        }
        result
    }

    /// True when the command's effective fd 0 resolves to the shared
    /// FUNCTION_STDIN buffer: no explicit `<` redirect wins and no virtual
    /// fd-0 endpoint shadows it (same predicate the drain above applies).
    pub(in crate::executor) fn function_stdin_is_command_source(&self, cmd: &CommandNode) -> bool {
        cmd.redirect_in.is_none()
            && self.virtual_fd_stdin_remaining(0).is_none()
            // rubash#1102/#1103: an exec-rebound fd 0 (file endpoint or
            // closed entry) is the command's source, not FUNCTION_STDIN.
            && !self.fd_table.is_closed(0)
            && !matches!(self.fd_table.read_endpoint(0), Some(FdReadEndpoint::File(_)))
            && self.function_stdin_remaining().is_some()
    }

    /// rubash#3792: the fd-0 winner is a `<&N` dup (the `&N` spelling —
    /// the `/dev/fd/N` path spelling is an alias OPEN, #1963, and stays
    /// on the open serve) of a descriptor that is open WRITE-only: no
    /// read endpoint, but a live write endpoint (`exec 3>f`). GNU's
    /// dup2 (redir.c:1193 do_redirection_internal) hands the consumer
    /// that write-only description itself, so the consumer's own reads
    /// fail EBADF and the consumer reports it. A text serve cannot
    /// model the description — stdin_string_for_command's dup arm
    /// declines it by design (#2101: the caller's descriptor path must
    /// surface the failure) — so a caller that can only consume text
    /// must stand down for a descriptor path whenever this returns
    /// Some. Returns the dup's source fd.
    pub(in crate::executor) fn fd0_write_only_dup_source(&self, cmd: &CommandNode) -> Option<u32> {
        let redirect = fd0_stdin_redirect_winner_redirect(cmd)?;
        if !matches!(redirect.kind, crate::parser::RedirectKind::DuplicateInput) {
            return None;
        }
        let target = self.expand_redirect_target(redirect);
        if !target.starts_with('&') {
            return None;
        }
        let (source, _) = super::execution_misc::redirect_target_fd_and_move(&target)?;
        if self.fd_table.read_endpoint(source).is_some() {
            return None;
        }
        if self.fd_table.write_endpoint(source).is_some() {
            return Some(source);
        }
        None
    }

    pub(in crate::executor) fn stdin_string_for_command(
        &self,
        cmd: &CommandNode,
    ) -> Option<String> {
        // Same fd-0 ordering as the mut variant (GNU redir.c
        // do_redirections): the last fd-0 input redirect in cmd.redirects
        // decides stdin; a `<`/`<&` after `<<`/`<<<` outranks the bodies.
        let last_fd0 = fd0_stdin_redirect_winner(cmd);
        match last_fd0.as_ref() {
            Some(crate::parser::RedirectKind::HereDoc) => {
                if let Some(redirect) = cmd.heredoc_redirects.iter().rev().find(|redirect| {
                    // rubash#3894: a `{var}<<` twin binds an allocated fd,
                    // never fd 0 — it is not an fd-0 stdin body.
                    !redirect.here_string
                        && redirect.fd_var.is_none()
                        && (redirect.fd.is_none() || redirect.fd == Some(0))
                }) {
                    if redirect.body_carrier.is_some() {
                        return Some(
                            self.expand_heredoc_body_readback_from_carrier(
                                &redirect.body_carrier,
                                redirect.body.as_deref(),
                            )
                            .text_lossy(),
                        );
                    }
                    if let Some(body) = redirect.body.as_deref() {
                        return Some(self.expand_heredoc_body_readback(body).text_lossy());
                    }
                }
            }
            Some(crate::parser::RedirectKind::HereString) => {
                if let Some(redirect) = cmd
                    .heredoc_redirects
                    .iter()
                    .rev()
                    .find(|redirect| redirect.here_string && redirect.fd == Some(0))
                {
                    if redirect.body_carrier.is_some() {
                        let mut input = self
                            .expand_heredoc_body_readback_from_carrier(
                                &redirect.body_carrier,
                                redirect.body.as_deref(),
                            )
                            .text_lossy();
                        input.push('\n');
                        return Some(input);
                    }
                    if let Some(body) = redirect.body.as_deref() {
                        if let Some(word) =
                            body.strip_prefix(crate::executor::markers::STORAGE_WORD_PREFIX)
                        {
                            // rubash#1965: the same storage arm as the mut
                            // ladder above — its decode-or-expand result must
                            // pass the value-boundary ANSI_C_IFS_GUARD strip
                            // the canonical funnel applies
                            // (expand_stored_here_string_word, &mut-only, so
                            // this &self ladder applies the identical strip).
                            let mut input = crate::executor::markers::strip_ansi_c_ifs_guard(
                                &decode_ansi_c_quoted_word(word)
                                    .unwrap_or_else(|| self.expand_word(word)),
                            );
                            input.push('\n');
                            return Some(input);
                        }
                        return Some(self.expand_heredoc_body_readback(body).text_lossy());
                    }
                }
                // Unnumbered `<<<` keeps its word in cmd.here_string; it is
                // handled at the bottom of this function.
                return cmd.here_string.as_ref().and_then(|word| {
                    if let Some(carrier) = &cmd.here_string_carrier {
                        if let crate::parser::StdinBody::Preexpanded(text) = carrier {
                            let mut input = text.clone();
                            input.push('\n');
                            return Some(input);
                        }
                    }
                    // Legacy fallback (should not be reached with typed carrier)
                    let mut input = if let Some(pre) = preexpanded_stdin_body(word) {
                        pre.to_string()
                    } else {
                        decode_ansi_c_quoted_word(word)
                            .unwrap_or_else(|| self.expand_embedded_parameters_for_heredoc(word))
                    };
                    input.push('\n');
                    Some(input)
                });
            }
            // A later `< file` / `<&N` / `<>` outranks stdin bodies.
            Some(_) => {}
            // No ordered redirect info (synthesized commands): legacy
            // body-first behavior.
            None => {
                if let Some(redirect) = cmd.heredoc_redirects.iter().rev().find(|redirect| {
                    // rubash#3894: a `{var}<<` twin binds an allocated fd,
                    // never fd 0 — it is not an fd-0 stdin body.
                    !redirect.here_string
                        && redirect.fd_var.is_none()
                        && (redirect.fd.is_none() || redirect.fd == Some(0))
                }) {
                    if let Some(carrier) = &redirect.body_carrier {
                        if let crate::parser::StdinBody::Preexpanded(text) = carrier {
                            let mut input = text.clone();
                            input.push('\n');
                            return Some(input);
                        }
                    }
                    if let Some(body) = redirect.body.as_deref() {
                        if let Some(word) =
                            body.strip_prefix(crate::executor::markers::STORAGE_WORD_PREFIX)
                        {
                            let mut input = decode_ansi_c_quoted_word(word)
                                .unwrap_or_else(|| self.expand_word(word));
                            input.push('\n');
                            return Some(input);
                        }
                        return Some(self.expand_heredoc_body_readback(body).text_lossy());
                    }
                }
                if let Some(carrier) = &cmd.heredoc_body {
                    if let crate::parser::StdinBody::Preexpanded(text) = carrier {
                        let mut input = text.clone();
                        input.push('\n');
                        return Some(input);
                    }
                }
                if let Some(body) = &cmd.heredoc {
                    return Some(self.expand_heredoc_body_readback(body).text_lossy());
                }
            }
        }

        if let Some(redirect) = &cmd.redirect_in {
            if redirect.fd.unwrap_or(0) != 0 {
                return None;
            }
            let target = self.expand_redirect_target(redirect);
            if is_closed_redirect_target(&target) {
                return None;
            }
            // `<&N` / `< /dev/fd/N` / `< /dev/std{N}` are fd aliases: fd 0
            // reads from fd N's current target, i.e. the shell's virtual
            // stdin/pipe — never the host path `/dev/stdin` maps to
            // (niubash#118: `cat < /dev/stdin` must consume the pipe
            // input, not block opening CONIN$). The two spellings are
            // different instructions, though (rubash#2256): `<&N` is a
            // dup2 — the consumer shares fd N's stream below — while
            // the path spelling is an open, which for a regular-file
            // endpoint re-opens the target and serves the whole file
            // without moving fd N.
            if let Some(source_fd) = redirect_target_fd(&target) {
                // rubash#2329: the descriptor the spelling names is
                // the one bound AT THE WINNER'S LIST POSITION
                // (redir.c:237 do_redirections) — an in-list plain
                // file binding serves a fresh read of that file;
                // the ambient resolutions below serve only unbound
                // or ambient-chained aliases.
                use crate::executor::external_setup::InListBinding;
                let winner_position = cmd
                    .redirects
                    .iter()
                    .rposition(|entry| {
                        entry.fd.unwrap_or(0) == 0
                            && entry.kind == redirect.kind
                            && self.expand_redirect_target(entry) == target
                    })
                    .unwrap_or(cmd.redirects.len());
                let in_list_verdict = self.in_list_binding(cmd, winner_position, source_fd);
                let effective_fd = match &in_list_verdict {
                    InListBinding::AmbientOf(ambient_fd) => *ambient_fd,
                    _ => source_fd,
                };
                // rubash#2479: a `<&N` dup winner shares the description
                // N is bound to AT THIS POSITION — when that binding is
                // itself an alias-spelling open (`3< /dev/fd/6`), the
                // description is the open (fresh for a regular-file
                // target), not the ambient fd the spelling names. The
                // AmbientOf verdict alone cannot tell the two apart (a
                // dup-bound source, `3<&6`, chains to the same verdict
                // and DOES share the ambient stream), so the dup winner
                // takes the fresh serve below exactly when the winning
                // in-list entry for its source is an alias open.
                let dup_of_alias_open =
                    matches!(redirect.kind, crate::parser::RedirectKind::DuplicateInput)
                        && matches!(in_list_verdict, InListBinding::AmbientOf(_))
                        && self.in_list_entry_is_alias_open(cmd, winner_position, source_fd);
                if !matches!(redirect.kind, crate::parser::RedirectKind::DuplicateInput)
                    || dup_of_alias_open
                {
                    if let InListBinding::File(path) = &in_list_verdict {
                        if let Ok(bytes) = std::fs::read(path) {
                            return Some(
                                crate::executor::substitution_metadata::bytes_to_shell_text(&bytes),
                            );
                        }
                        return None;
                    }
                    // rubash#2276: a socket endpoint's spelling-open
                    // fails ENXIO (see fd_alias_spelling_open_error) —
                    // decline the text serve instead of falling
                    // through to the stream serve below, which is the
                    // `<&N` dup model. The reject gate reports the
                    // failure for gated commands; an ungated
                    // synthesized command must not stream the socket
                    // either.
                    if !matches!(
                        in_list_verdict,
                        InListBinding::Other | InListBinding::Closed
                    ) && self.fd_alias_spelling_open_error(effective_fd).is_some()
                    {
                        return None;
                    }
                    let reopen_path = match &in_list_verdict {
                        InListBinding::AmbientOf(ambient_fd) => {
                            self.fd_alias_reopen_path(*ambient_fd)
                        }
                        InListBinding::NotBound => self.fd_alias_reopen_path(source_fd),
                        _ => None,
                    };
                    if let Some(path) = reopen_path {
                        if let Ok(bytes) = std::fs::read(&path) {
                            return Some(
                                crate::executor::substitution_metadata::bytes_to_shell_text(&bytes),
                            );
                        }
                    }
                }
                if let Some(input) = self.virtual_fd_stdin_remaining(effective_fd) {
                    // GNU dup2 hands the consumer the live stream: bytes
                    // it took are gone for the next reader (procsub.tests
                    // count_lines `wc -l < $1` five times → 1,0,0,0,0).
                    self.fd_table.drain_input_to_eof(effective_fd);
                    return Some(input);
                }
                if source_fd == 0
                    && !self.fd_table.is_closed(0)
                    && !matches!(
                        self.fd_table.read_endpoint(0),
                        Some(FdReadEndpoint::File(_))
                    )
                {
                    // rubash#2249 (via #2256 wave 2): FUNCTION_STDIN is
                    // fd 0's mirror only while fd 0 itself is unbound —
                    // a function call's `<>` bind (or an exec rebind)
                    // installs a real File endpoint on fd 0, and a
                    // `<&0` dup must serve THAT endpoint (the fall-
                    // through below), not the caller's staged stage
                    // buffer. The guard mirrors
                    // function_stdin_is_command_source's predicate.
                    if let Some(input) = self.shell_state.env_vars.get(FUNCTION_STDIN) {
                        return Some(input.clone());
                    }
                }
                // No virtual input on the fd: duplicate its real endpoint.
                // fd 0 inherited from the process dups the real stdin
                // handle — a terminal blocks, matching GNU; a null/closed
                // stdin yields EOF.
                // rubash#2793: a socket endpoint drains through recv
                // (read_fd_read_endpoint_bytes) — the File form's
                // read_to_end reaches ReadFile, which rejects a socket.
                // Raw fd bytes are not necessarily UTF-8 (fd_redirects
                // c_external_cat_reads_raw_bytes: `exec 3<bin; cat <&3`
                // must stream 0xff through). Read bytes and re-encode to
                // shell text; callers decode on the way out.
                match self.read_fd_read_endpoint_bytes(effective_fd, &target) {
                    Ok(buf) => {
                        return Some(crate::executor::substitution_metadata::bytes_to_shell_text(
                            &buf,
                        ));
                    }
                    Err(_) => {
                        // rubash#2101: a hard read error is not an
                        // empty stream — a dup of a directory fd reads
                        // EISDIR (GNU's reader reports it and fails).
                        // Decline the text channel so the caller's
                        // descriptor path surfaces the failure.
                        return None;
                    }
                }
            }
            // The string channel never slurps a socket (vfs audit
            // §3.3, slice S2): a net target's bytes exist only as the
            // command reads them, and a connected UDP socket has no
            // EOF to slurp to. Decline by registry class — the bind
            // machinery performs the netopen itself and surfaces its
            // errors there. (Before the registry, this decline
            // happened only by accident, when the mapped pseudo-path
            // failed to open as a file.)
            if crate::special_paths::is_net_redirect_target(&target) {
                return None;
            }
            // rubash#2240: anchor at the session cwd with the same
            // ladder as open_input_redirect — the text channel's
            // create (for a `<>` word) and slurp open below are real
            // opens of the operand, and the bare mapped path resolved
            // them against the STARTUP directory after any cd (a
            // function call's `<>` staged the startup tree's file,
            // and the create planted a stray there). The empty word
            // stays un-joined (the #2211 empty-operand rule).
            let path = if target.is_empty() {
                shell_path_to_windows(&target, &self.shell_state.env_vars)
            } else {
                self.session_path(crate::executor::path::windows_operand_file_path(
                    shell_path_to_windows(&target, &self.shell_state.env_vars),
                    &self.shell_state.env_vars,
                ))
            };
            if redirect.append {
                // rubash#3875: this create performs the `<>` entry's
                // O_RDWR|O_CREAT open (the create side effect is the
                // redirection's, rubash#264) - when an earlier walk
                // already parked the entry's one open, skip it; when
                // this serve performs it, park the handle in the
                // pending channel instead of dropping it, so the
                // reject gate and the bind adopt the same description
                // rather than re-opening a file the umask may have
                // created without owner access (rubash#3828).
                let entry_position = cmd
                    .redirects
                    .iter()
                    .rposition(|entry| {
                        entry.fd.unwrap_or(0) == 0
                            && matches!(
                                entry.kind,
                                crate::parser::RedirectKind::Input
                                    | crate::parser::RedirectKind::ReadWrite
                            )
                            && self.expand_redirect_target(entry) == target
                    })
                    .unwrap_or(cmd.redirects.len());
                let already_parked = self
                    .pending_preopened_redirects
                    .borrow()
                    .get(&entry_position)
                    .is_some_and(|(recorded, _, _)| recorded == &target);
                if !already_parked {
                    if let Ok(file) = OpenOptions::new()
                        .create(true)
                        .read(true)
                        .write(true)
                        .open(&path)
                    {
                        self.store_pending_preopened(
                            entry_position,
                            &target,
                            FileFd::from_file(file, path.clone()),
                        );
                    }
                }
            }
            // Q11 /proc P1 (docs/proc-vfs-plan.md hook B): synthetic files
            // are served before the filesystem (read/cat/heredoc stdin path).
            if let Some(bytes) = crate::special_paths::synthetic_proc_content(&target) {
                return Some(crate::executor::substitution_metadata::bytes_to_shell_text(
                    &bytes,
                ));
            }
            // rubash#1103: the null device is an immediate EOF, not a live
            // character device — declining here made `cat </dev/null`
            // inside a pipeline-stage group fall through to the ambient
            // stage buffer and print the pipe bytes. GNU reads /dev/null
            // as empty, always.
            if is_null_device(&target) {
                return Some(String::new());
            }
            // GNU redir.c dup2's the descriptor — a character device has
            // no EOF, so slurping blocks forever on the console
            // (test.tests `t -t 0 < /dev/tty` hung via
            // function_call_stdin). Decline the text channel; the caller
            // binds the live fd for the command's duration instead.
            //
            // rubash#1820: the device check and the slurp below must use
            // ONE open. The check used to File::open the target and drop
            // it, and fs::read_to_string then opened it again; on a FIFO
            // the throwaway check open consumes the rendezvous pairing
            // and the slurp open waits for a second writer (or reads
            // EOF in the zero-writer gap), while GNU opens a redirect
            // target exactly once (redir.c do_redirection_internal).
            // A `<(cmd)` temp path is a pipe carrier, not a file: reopening
            // it must resume at the shared offset, not replay the contents
            // (subst.c:7143 command_substitute / redir.c dup semantics).
            // (Consulted before the open, as before: a carrier path need
            // not be openable as a plain path at all.)
            if let Some(bytes) = self.procsub_stream_take(&path) {
                return Some(crate::executor::substitution_metadata::bytes_to_shell_text(
                    &bytes,
                ));
            }
            // rubash#1903: on Windows a WinuxCmd fifo marker IS a regular
            // file on disk, so the plain File::open below succeeds
            // instantly and the slurp returns the 7 marker bytes — no
            // rendezvous server is ever created and the writer side
            // waits forever for a peer (the #2014 CI hang: `cat < f`
            // and `read x < g` shapes). The text channel's one open of
            // a marker is the read side of the named-pipe rendezvous,
            // resolved exactly like open_input_redirect's consume arm
            // (GNU's single open, redir.c do_redirection_internal).
            #[cfg(windows)]
            {
                let win_path = self.session_path(crate::executor::path::windows_operand_file_path(
                    shell_path_to_windows(&target, &self.shell_state.env_vars),
                    &self.shell_state.env_vars,
                ));
                if let Some(result) =
                    crate::winuxcmd_fifo::slurp_marker_bytes(&win_path, &self.shell_state.env_vars)
                {
                    let buf = result.ok()?;
                    return String::from_utf8(buf).ok();
                }
            }
            // rubash#3268: the slurp's one open is a shell-process
            // redirect open like the ladders above — from a deleted
            // cwd the joined spelling dies at its dead component, so
            // when the cwd anchor applies for the relative operand
            // the open spends it instead; the handle checks below run
            // on whichever handle answered (the rubash#1820 one-open
            // rule is preserved: classification and slurp still share
            // the single open).
            let mut file = {
                #[cfg(unix)]
                let anchored = {
                    let fs_operand = self.redirect_target_filesystem_path(&target);
                    if fs_operand.is_relative() {
                        self.open_via_cwd_anchor(&fs_operand, libc::O_RDONLY, 0)
                    } else {
                        None
                    }
                };
                #[cfg(not(unix))]
                let anchored: Option<io::Result<File>> = None;
                match anchored {
                    Some(result) => result.ok()?,
                    None => File::open(&path).ok()?,
                }
            };
            {
                #[cfg(unix)]
                use std::os::unix::io::AsRawFd;
                #[cfg(windows)]
                use std::os::windows::io::AsRawHandle;
                #[cfg(windows)]
                let raw = file.as_raw_handle() as crate::fd::HANDLE;
                #[cfg(unix)]
                let raw = file.as_raw_fd() as crate::fd::HANDLE;
                if crate::fd::is_char_device_handle(raw) {
                    return None;
                }
            }
            use std::io::Read as _;
            let mut buf = Vec::new();
            file.read_to_end(&mut buf).ok()?;
            // fs::read_to_string equivalence: invalid UTF-8 declines
            // the text channel exactly as the two-open version did.
            return String::from_utf8(buf).ok();
        }

        if let Some(input) = self.virtual_fd_stdin_remaining(0) {
            return Some(input);
        }

        // rubash#1102/#1103: an exec-installed fd 0 in the fd table shadows
        // the ambient FUNCTION_STDIN buffer. Inside a pipeline stage,
        // `exec <file` / `exec <&-` rebinds fd 0 for the rest of the stage
        // (GNU redir.c: the redirection is permanent in the forked stage
        // shell), so string-stdin consumers must read the rebound endpoint,
        // not the pipe bytes that were current before the exec. A closed
        // fd 0 is EOF; a file endpoint streams its remaining bytes
        // through the shared-offset dup in open_fd_read_endpoint_stream
        // (this face consumes fd 0's OWN stream — no alias open happens
        // here, so the fresh-open dispatch must not replay it).
        if self.fd_table.is_closed(0) {
            return Some(String::new());
        }
        if matches!(
            self.fd_table.read_endpoint(0),
            Some(FdReadEndpoint::File(_))
        ) {
            // rubash#2793: same socket-aware drain as the dup arm
            // above (read_fd_read_endpoint_bytes) — an exec-bound
            // fd 0 may be a netopen socket.
            match self.read_fd_read_endpoint_bytes(0, "fd 0") {
                Ok(buf) => {
                    return Some(crate::executor::substitution_metadata::bytes_to_shell_text(
                        &buf,
                    ));
                }
                Err(_) => {
                    // rubash#2101: same decline as the dup arm above —
                    // an exec-bound directory's EISDIR is not an empty
                    // stream. Returning None (not the ambient buffer
                    // below) keeps the endpoint's shadow over
                    // FUNCTION_STDIN; descriptor-path consumers then
                    // surface the read failure themselves.
                    return None;
                }
            }
        }

        // Check for FUNCTION_STDIN (set by pipeline execution for builtins)
        if let Some(input) = self.function_stdin_remaining() {
            return Some(input);
        }

        let word = cmd.here_string.as_ref()?;
        if let Some(carrier) = &cmd.here_string_carrier {
            if let crate::parser::StdinBody::Preexpanded(text) = carrier {
                let mut input = text.clone();
                input.push('\n');
                return Some(input);
            }
        }
        // Legacy fallback (should not be reached with typed carrier)
        let mut input = if let Some(pre) = preexpanded_stdin_body(word) {
            pre.to_string()
        } else {
            decode_ansi_c_quoted_word(word)
                .unwrap_or_else(|| self.expand_embedded_parameters_for_heredoc(word))
        };
        input.push('\n');
        Some(input)
    }

    /// rubash#1642: the stdin text `source /dev/stdin` must read for a
    /// command — GNU source.def opens /dev/stdin, a dup of fd 0, so the
    /// bytes are whatever fd 0 is bound to for this command (its own
    /// `< file` / `<<<` / `<<EOF` redirections, an enclosing scope's fd-0
    /// binding, or the pipeline stage buffer), resolved by the same
    /// ladder every other stdin consumer uses. None when no channel
    /// binds stdin (plain inherited process stdin).
    pub(crate) fn command_stdin_text(&self, cmd: &CommandNode) -> Option<String> {
        self.stdin_string_for_command(cmd)
    }

    /// rubash#1642: whether the command carries its own fd-0 input
    /// redirection. When it does but resolves to no text (missing file,
    /// closed fd), `source /dev/stdin` must source nothing rather than
    /// fall through to a process stdin GNU never consults for it.
    pub(crate) fn command_has_fd0_input_redirect(&self, cmd: &CommandNode) -> bool {
        fd0_stdin_redirect_winner(cmd).is_some()
    }
}

/// rubash#2131: one descriptor's fd-alias fact as the sync states
/// it — the same three shapes the entries loop writes (a referent
/// target, a device-class access mark, the closed tombstone), plus
/// the two judgments a not-yet-bound redirect can require: copy
/// another descriptor's fact (a dup — GNU's dup2 hands over the
/// source's open file description) and leave the standing fact alone
/// (shapes the mark vocabulary cannot express, e.g. a net socket).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::executor) enum FdFactMark {
    Target(String),
    Access(String),
    Closed,
    DupOf(u32),
    Unchanged,
}

/// Decompose an engine-minted access mark into the entries loop's
/// (class, can_r, can_w) variables. The mark's first byte is a class
/// letter the sync itself minted (the evaluator's alphabet
/// p/c/d/n/f/s — ASCII by construction); it is matched as a BYTE so
/// no byte->char widening is involved
/// (scripts/check-utf8-boundary-hygiene.sh). An empty or unknown
/// mark decomposes to the pipe default, the historical ambient
/// fallback.
fn access_mark_parts(mark: &str) -> (char, bool, bool) {
    let class = match mark.as_bytes().first() {
        Some(b'c') => 'c',
        Some(b'd') => 'd',
        Some(b'n') => 'n',
        Some(b's') => 's',
        Some(b'f') => 'f',
        _ => 'p',
    };
    (class, mark.contains('r'), mark.contains('w'))
}

/// The FD0_MIRROR_FACT encoding of a fact (`T:` target, `A:` access
/// mark — empty after the colon is the closed tombstone, `D:` dup
/// source); None for `Unchanged`, which records no key.
pub(in crate::executor) fn encode_fd_fact_mark(mark: &FdFactMark) -> Option<String> {
    match mark {
        FdFactMark::Target(target) => Some(format!("T:{target}")),
        FdFactMark::Access(access) => Some(format!("A:{access}")),
        FdFactMark::Closed => Some("A:".to_string()),
        FdFactMark::DupOf(source) => Some(format!("D:{source}")),
        FdFactMark::Unchanged => None,
    }
}

/// The fd-0 input redirect that wins under GNU left-to-right application
/// (redir.c do_redirections): the last cmd.redirects entry targeting fd 0
/// whose kind supplies stdin (`<`, `<&`, `<>`, `<&-`, `<<`, `<<<`).
/// Returns None when the command carries no ordered redirect info.
pub(in crate::executor) fn fd0_stdin_redirect_winner(
    cmd: &CommandNode,
) -> Option<crate::parser::RedirectKind> {
    cmd.redirects
        .iter()
        .rev()
        .find(|redirect| {
            // GNU redir.c:963-968 (REDIR_VARASSIGN): a `{var}` entry
            // binds a freshly allocated descriptor, never fd 0 — it
            // can never win the fd-0 stdin decision (rubash#3894).
            // Same exclusion the sibling
            // fd0_stdin_redirect_winner_redirect already carries (#2131).
            redirect.fd_var.is_none()
                && redirect.fd.unwrap_or(0) == 0
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::ReadWrite
                        | crate::parser::RedirectKind::CloseInput
                        | crate::parser::RedirectKind::HereDoc
                        | crate::parser::RedirectKind::HereString
                )
        })
        .map(|redirect| redirect.kind.clone())
}

/// rubash#2131: the winning fd-0 input redirect itself (the redirect
/// `fd0_stdin_redirect_winner` selects), for callers that need its
/// target, not just its kind. A `{var}` redirect binds no fixed
/// descriptor and never wins here.
pub(in crate::executor) fn fd0_stdin_redirect_winner_redirect(
    cmd: &CommandNode,
) -> Option<&crate::parser::Redirect> {
    cmd.redirects.iter().rev().find(|redirect| {
        redirect.fd_var.is_none()
            && redirect.fd.unwrap_or(0) == 0
            && matches!(
                redirect.kind,
                crate::parser::RedirectKind::Input
                    | crate::parser::RedirectKind::DuplicateInput
                    | crate::parser::RedirectKind::ReadWrite
                    | crate::parser::RedirectKind::CloseInput
                    | crate::parser::RedirectKind::HereDoc
                    | crate::parser::RedirectKind::HereString
            )
    })
}

/// rubash#1902: whether an fd-0 binding that stages the FUNCTION_STDIN
/// mirror (bind_command_fd0_input's text branch, the flat-subshell
/// region feed in ast_exec) leaves the pipeline-stage pipe fact
/// (FD0_STAGE_PIPE) standing. The mirror rebinds fd 0 to the command's
/// OWN input source, superseding the inter-stage pipe the fact
/// describes — GNU applies the element's redirections after do_piping
/// (execute_cmd.c:2620). The fact survives only when that source is
/// itself a pipe in GNU: heredocs and here-strings are fed through
/// pipes (redir.c here_document_to_fd), and a process-substitution
/// target is a pipe whatever its transport (streamed endpoint or
/// collected text). No fd-0 winner in the redirects list means the
/// staged text came from the node's heredoc fields — pipes again.
pub(in crate::executor) fn fd0_mirror_binding_keeps_pipe_fact(cmd: &CommandNode) -> bool {
    let winner = cmd.redirects.iter().rev().find(|redirect| {
        redirect.fd.unwrap_or(0) == 0
            && matches!(
                redirect.kind,
                crate::parser::RedirectKind::Input
                    | crate::parser::RedirectKind::DuplicateInput
                    | crate::parser::RedirectKind::ReadWrite
                    | crate::parser::RedirectKind::CloseInput
                    | crate::parser::RedirectKind::HereDoc
                    | crate::parser::RedirectKind::HereString
            )
    });
    match winner {
        None => true,
        Some(redirect) => match redirect.kind {
            crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString => true,
            _ => redirect.target.starts_with("<("),
        },
    }
}

pub(crate) fn write_stdout_bytes(output: &[u8]) -> io::Result<()> {
    // Builtins that write directly to the process stdout (set -o, declare,
    // alias, ...) must still be captured by command substitution and
    // pipeline stage capture. Thread-local capture makes that visible to
    // every writer, not just the Executor-aware write_default_stdout path.
    if stdout_capture_active() {
        return stdout_capture_write(output);
    }
    write_real_stdout_uncaptured(output)
}

/// Flush the process stdio stdout buffer (rubash#2174). The uncaptured
/// write path above ends at the Rust std stdout handle, whose internal
/// line buffer keeps a block pending when it carries no newline; bytes
/// in that buffer belong to the REAL process stdout by construction
/// (capture writes never enter it). GNU never lets such bytes linger
/// across a command boundary (execute_cmd.c:5648
/// execute_builtin_or_function: fflush (stdout) after each builtin or
/// function, before undoing redirections), because any foreign writer
/// on the shared fd — an external command, a pipeline stage, a
/// process-substitution consumer, a background child — writes straight
/// to the fd and would overtake the pending bytes. The caller
/// (execute_materialized_command) invokes this at the completion of
/// every simple command, which keeps the invariant that the buffer is
/// empty at every command boundary. With an empty buffer this is a
/// no-op check (no syscall); stderr needs no twin — both of its write
/// arms (write_stderr_bytes) write through unbuffered handles.
pub(crate) fn flush_process_stdout() {
    use std::io::Write;
    let _ = std::io::stdout().flush();
}

/// Write to the REAL process stdout object, ignoring any active thread-local
/// capture. This is the destination a `Stdout` endpoint's dup record `None`
/// names: GNU `N>&M` (redir.c:1169-1170 `dup2 (redir_fd, redirector)`)
/// copies the open file description CURRENT at dup time, so a dup made while
/// fd 1 was the process stdout keeps referring to that object. The
/// command-substitution child later installs its capture pipe with
/// `dup2 (fildes[1], 1)` (subst.c:7320) — a NEW open file description that
/// replaces only fd 1 — so writes through the dup'd fd still reach the
/// process stdout and escape the substitution (rubash#368:
/// `{ v=$(cmd 3>&1 1>&4); } 4>&1` must print the fd-1 half outside).
pub(crate) fn write_real_stdout_uncaptured(output: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    {
        return trace_stdio_write("stdout", output.len(), || {
            windows_raw_stdio::write_stdout(output)
        });
    }

    #[cfg(not(windows))]
    {
        trace_stdio_write("stdout", output.len(), || {
            std::io::stdout().lock().write_all(output)
        })
    }
}

/// Global stdout write honoring the thread-local capture used by command
/// substitution and pipeline stages. Builtins that write through a plain
/// `std::io::Stdout` handle (set -o, declare -p, shopt) must route through
/// here so their output is captured too.
pub(crate) fn write_global_stdout(output: &[u8]) -> io::Result<()> {
    if stdout_capture_active() {
        return stdout_capture_write(output);
    }
    write_stdout_bytes(output)
}

/// A `std::io::Write` adapter over the global capture-aware stdout.
pub(crate) struct GlobalStdout;

impl std::io::Write for GlobalStdout {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        write_global_stdout(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

thread_local! {
    static STDOUT_CAPTURE: std::cell::RefCell<Option<Vec<u8>>> =
        const { std::cell::RefCell::new(None) };
    /// Outer capture buffers parked by nested `begin_stdout_capture`
    /// scopes, oldest first. A dup2'd fd (`2>&1`) keeps writing to the
    /// pipe it was dup'd under — the parked buffer of its generation —
    /// even while a nested command substitution owns the active slot
    /// (rubash#223).
    static STDOUT_CAPTURE_PARKED: std::cell::RefCell<Vec<Vec<u8>>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// niubash#345: the shell-side pipeline producer's fd-1 destination,
    /// attached to the capture FRAME that `run_shell_writer_pipeline` opened
    /// for the producing stage. While this frame is on top, fd-1 writes go
    /// to the next stage's OS pipe (SIGPIPE-shaped 141 when the consumer
    /// exits). Nested capture scopes (an inner pipeline's stage bodies, a
    /// command substitution) get `None`, so only the producing element's own
    /// stream — and its pipeline's final placement — leaves through the pipe.
    static STDOUT_CAPTURE_STREAM: std::cell::RefCell<Option<crate::fd::HANDLE>> =
        const { std::cell::RefCell::new(None) };
    /// The enclosing frames' stream targets, parked by `begin_stdout_capture`
    /// and restored by `restore_stdout_capture` (parallel to
    /// `STDOUT_CAPTURE_PARKED`).
    static STDOUT_STREAM_PARKED: std::cell::RefCell<Vec<Option<crate::fd::HANDLE>>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// rubash#4445: the active capture frame's dead-pipe byte budget.
    /// Armed by a pipeline stage funnel when the downstream stage
    /// never reads its stdin: the frame then models a reader-less
    /// pipe, so appends fail with a broken pipe once the budget —
    /// the OS pipe capacity — is exhausted (GNU BUG_PUTIOERR
    /// semantics). Nested frames park it like the stream target.
    static STDOUT_CAPTURE_BUDGET: std::cell::RefCell<Option<usize>> =
        const { std::cell::RefCell::new(None) };
    /// The enclosing frames' budgets, parked by `begin_stdout_capture`
    /// and restored by `restore_stdout_capture`.
    static STDOUT_CAPTURE_BUDGET_PARKED: std::cell::RefCell<Vec<Option<usize>>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// rubash#1141: the armed production-timing recorder (timed_input.rs)
    /// for the producer currently executing on this thread — a pipeline
    /// stage or a process-substitution body. Capture appends note their
    /// arrival against it; nested producers park the outer recorder.
    static CAPTURE_TIMING: std::cell::RefCell<Option<super::timed_input::SharedCaptureTiming>> =
        const { std::cell::RefCell::new(None) };
    static CAPTURE_TIMING_PARKED: std::cell::RefCell<
        Vec<Option<super::timed_input::SharedCaptureTiming>>,
    > = const { std::cell::RefCell::new(Vec::new()) };
}

/// rubash#1141: arm a fresh production-timing recorder for the producer
/// about to run (a pipeline stage in the sequential driver, or a
/// process-substitution body), parking any outer one. Returns the
/// recorder the caller finishes into a `TimedInput` once production
/// completes; pair with `end_capture_timing`.
pub(in crate::executor) fn begin_capture_timing() -> super::timed_input::SharedCaptureTiming {
    let recorder = std::rc::Rc::new(std::cell::RefCell::new(
        super::timed_input::CaptureTiming::new(),
    ));
    CAPTURE_TIMING.with(|slot| {
        let previous = slot.borrow_mut().replace(recorder.clone());
        CAPTURE_TIMING_PARKED.with(|parked| parked.borrow_mut().push(previous));
    });
    recorder
}

/// rubash#1141: disarm the current timing recorder, restoring the
/// parked outer one (counterpart of `begin_capture_timing`).
pub(in crate::executor) fn end_capture_timing() {
    CAPTURE_TIMING.with(|slot| {
        let previous = CAPTURE_TIMING_PARKED.with(|parked| parked.borrow_mut().pop());
        *slot.borrow_mut() = previous.flatten();
    });
}

fn capture_timing_with(f: impl FnOnce(&mut super::timed_input::CaptureTiming)) {
    CAPTURE_TIMING.with(|slot| {
        let recorder = slot.borrow().clone();
        if let Some(recorder) = recorder {
            f(&mut recorder.borrow_mut());
        }
    });
}

/// rubash#1141: note one append to the thread-local capture against the
/// armed timing recorder (no-op when none is armed).
pub(in crate::executor) fn capture_timing_note_thread(appended: &[u8], new_raw_len: usize) {
    capture_timing_with(|timing| timing.note_thread(appended, new_raw_len));
}

/// rubash#1141: note one append to an executor's field capture against
/// the armed timing recorder (no-op when none is armed).
pub(in crate::executor) fn capture_timing_note_field(appended: &[u8], new_raw_len: usize) {
    capture_timing_with(|timing| timing.note_field(appended, new_raw_len));
}

/// rubash#1141: snapshot the field (prefix) sink's totals at a
/// field++thread capture assembly merge point.
pub(in crate::executor) fn capture_timing_set_prefix(field_bytes: &[u8]) {
    capture_timing_with(|timing| timing.set_prefix(field_bytes));
}

/// niubash#345: the active capture frame's pipeline-pipe target, if this
/// frame belongs to a shell-side pipeline producer.
pub(in crate::executor) fn active_capture_stream() -> Option<crate::fd::HANDLE> {
    STDOUT_CAPTURE_STREAM.with(|stream| *stream.borrow())
}

/// niubash#345: bind (or clear) the active capture frame's pipeline-pipe
/// target. Called by the pipeline stage helpers right after they open their
/// capture frame, so a producing element streams while every nested frame
/// (inner pipeline stages, substitutions) keeps capturing.
pub(in crate::executor) fn set_capture_stream(stream: Option<crate::fd::HANDLE>) {
    STDOUT_CAPTURE_STREAM.with(|slot| *slot.borrow_mut() = stream);
}

/// rubash#4445: byte capacity of the pipe a dead-pipe capture frame
/// models — the Linux default pipe capacity (16 pages). The
/// modernish BUG_PUTIOERR probe writes ~67,000 bytes, just past it.
pub(in crate::executor) const DEAD_PIPE_CAPACITY: usize = 65536;

/// rubash#4445: arm (or clear) the active capture frame's dead-pipe
/// byte budget. Called by the pipeline stage funnels when the
/// driver marked the stage's downstream as never reading stdin.
pub(in crate::executor) fn set_stdout_capture_budget(budget: Option<usize>) {
    STDOUT_CAPTURE_BUDGET.with(|slot| *slot.borrow_mut() = budget);
}

/// rubash#4445: how many of the next `len` capture bytes fit the
/// active frame's dead-pipe budget (all of them when no budget is
/// armed). Consumes the budget for the returned count; the caller
/// appends that prefix and fails the write as a broken pipe when
/// it is short — the reader-less pipe is full.
fn stdout_capture_budget_take(len: usize) -> usize {
    STDOUT_CAPTURE_BUDGET.with(|budget| {
        let mut budget = budget.borrow_mut();
        match &mut *budget {
            Some(remaining) => {
                let take = (*remaining).min(len);
                *remaining -= take;
                take
            }
            None => len,
        }
    })
}

/// rubash#4445: the io error a dead-pipe capture write fails with
/// once its budget is exhausted.
fn dead_pipe_error() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Broken pipe")
}

/// Background-output capture pipe for async children spawned while a stdout
/// capture is active (rubash#169). GNU's command-substitution child holds a
/// REAL pipe as fd 1 (subst.c:7143 command_substitute), so `{ cmd; } & wait`
/// inside `$( )` captures the async child's output: every forked async child
/// inherits the same pipe write end and the kernel merges their writes.
/// rubash runs substitution bodies in-process against a Vec capture, so an
/// OS-spawned background child cannot write into it — instead the first
/// background spawn under an active capture creates ONE pipe for the capture
/// scope; every background child's stdout is a duplicate of its write end
/// (kernel-order merge, exactly GNU), and the read end is drained into the
/// capture buffer when the writers are reaped (`wait`) or when the capture
/// scope ends — the blocking drain-to-EOF reproduces GNU's semantics where
/// the parent reading the substitution pipe waits for every async child that
/// inherited fd 1.
struct BackgroundCapture {
    read: std::fs::File,
    /// The pipe's original write handle, kept open for the scope so later
    /// background spawns can duplicate it. Closed by the drain before
    /// reading (EOF then means "every spawned writer has exited").
    write: crate::fd::HANDLE,
    write_open: bool,
    writer_pids: std::collections::HashSet<u32>,
}

impl BackgroundCapture {
    /// Hand out one more write end (owned File) for a background child.
    fn duplicate_write(&self) -> Option<std::fs::File> {
        if !self.write_open {
            return None;
        }
        let dup = crate::fd::duplicate_handle(self.write).ok()?;
        Some(crate::fd::handle_to_file(dup))
    }

    /// Read every byte currently sitting in the pipe WITHOUT waiting for EOF
    /// (the scope's original write end is still open, so a blocking read
    /// would never see EOF). Called when the last registered child exits:
    /// everything a dead child wrote is already in the pipe, so a
    /// read-until-empty loop collects exactly its output at the moment the
    /// shell observed the exit — the ordering GNU's shared pipe gets from
    /// the kernel.
    fn drain_available(&mut self) -> std::io::Result<Vec<u8>> {
        crate::fd::read_available(&self.read)
    }

    /// Close the original write end, then read to EOF. EOF arrives once every
    /// background child that holds a duplicated write end has exited — the
    /// same condition GNU's substitution-pipe read blocks on.
    fn drain(&mut self) -> std::io::Result<Vec<u8>> {
        if self.write_open {
            crate::fd::close_handle(self.write);
            self.write_open = false;
        }
        let mut buffer = Vec::new();
        self.read.read_to_end(&mut buffer)?;
        Ok(buffer)
    }
}

thread_local! {
    static BG_CAPTURE: std::cell::RefCell<Option<BackgroundCapture>> =
        const { std::cell::RefCell::new(None) };
    static BG_CAPTURE_SAVED: std::cell::RefCell<Vec<Option<BackgroundCapture>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Reserve a stdout pipe write end for a background child spawned under an
/// active capture. Creates the scope's pipe on first use; subsequent calls
/// duplicate the same write end so every background child of the capture
/// scope shares one pipe (kernel-order merge).
pub(in crate::executor) fn background_capture_write_end() -> Option<std::fs::File> {
    if !stdout_capture_active() {
        return None;
    }
    BG_CAPTURE.with(|capture| {
        let mut capture = capture.borrow_mut();
        if capture.is_none() {
            let (read, write) = crate::fd::create_capture_pipe().ok()?;
            *capture = Some(BackgroundCapture {
                read: crate::fd::handle_to_file(read),
                write,
                write_open: true,
                writer_pids: std::collections::HashSet::new(),
            });
        }
        capture
            .as_ref()
            .and_then(BackgroundCapture::duplicate_write)
    })
}

/// Record that the just-spawned background child `pid` holds a capture write
/// end (called after a successful spawn).
pub(in crate::executor) fn register_background_capture_writer(pid: u32) {
    BG_CAPTURE.with(|capture| {
        if let Some(state) = capture.borrow_mut().as_mut() {
            state.writer_pids.insert(pid);
        }
    });
}

/// A background child that held a capture write end left the live set
/// (reaped by `wait` / refresh). When it was the last writer, drain the pipe
/// now — bytes already written land in the capture buffer at the point the
/// shell observed the child's exit, preserving the `& ... wait; echo after`
/// ordering GNU's single shared pipe produces. Returns the drained bytes (empty
/// when writers remain or no capture pipe exists).
pub(in crate::executor) fn retire_background_capture_writer(pid: u32) -> Vec<u8> {
    BG_CAPTURE.with(|capture| {
        let mut capture = capture.borrow_mut();
        let Some(state) = capture.as_mut() else {
            return Vec::new();
        };
        let was_writer = state.writer_pids.remove(&pid);
        if was_writer && state.writer_pids.is_empty() {
            state.drain_available().unwrap_or_default()
        } else {
            Vec::new()
        }
    })
}

pub(in crate::executor) fn stdout_capture_active() -> bool {
    STDOUT_CAPTURE.with(|capture| capture.borrow().is_some())
}

/// Write one chunk to a capture stream (a frame's armed pipeline pipe),
/// normalizing a broken pipe to `io::ErrorKind::BrokenPipe` so callers
/// that translate io errors can recover the SIGPIPE shape.
fn write_capture_stream(stream: crate::fd::HANDLE, output: &[u8]) -> io::Result<()> {
    crate::fd::write_all(stream, output).map_err(|error| {
        if is_broken_pipe_error(&error) {
            io::Error::new(
                io::ErrorKind::BrokenPipe,
                "pipeline consumer closed the pipe",
            )
        } else {
            error
        }
    })
}

pub(in crate::executor) fn stdout_capture_write(output: &[u8]) -> io::Result<()> {
    // rubash#1237 (item 4): a capture frame armed with a pipeline stream
    // (the niubash#345 shell-writer producer frame, or a streaming tail)
    // has the OS pipe as its fd-1 destination. GNU binds the element's
    // pipe to fd 1 and dups fd 2 onto the SAME open file description
    // (execute_cmd.c:2702-2723 execute_pipeline, redir.c:1169-1170 dup2),
    // so every write resolving to the element's stdout object lands on
    // the one channel in write order. Buffering this frame's writes
    // while the fd-1 endpoint arm streams its writes live splits the
    // merged fd1/fd2 pair across two sinks flushed at different times
    // (the stream in real time, the frame at stage end) and destroys
    // the interleave — `(echo o1; echo e >&2; echo o2) 2>&1 | cat`
    // printed o1/o2/e. Route the frame's writes to its stream at write
    // time, whatever fd or helper carried them; unarmed frames keep
    // buffering exactly as before.
    if let Some(stream) = active_capture_stream() {
        return write_capture_stream(stream, output);
    }
    // rubash#4445: a frame modeling a reader-less pipe accepts only
    // its remaining budget; the excess write fails as a broken pipe.
    let take = stdout_capture_budget_take(output.len());
    let fitted = &output[..take];
    STDOUT_CAPTURE.with(|capture| {
        if let Some(buffer) = capture.borrow_mut().as_mut() {
            // rubash#4189: bytes a background writer (a `<(...)`
            // producer whose fd 2 resolved to this scope, rubash#2484)
            // already pushed into the background capture pipe were
            // written BEFORE this foreground chunk in GNU's order —
            // GNU's substitution child and the foreground share one
            // pipe and the kernel merges by arrival (subst.c:7143).
            // Drain what has arrived before appending, so the merge
            // point is the write point instead of the scope-end drain
            // (which stays as the backstop for bytes that arrive
            // after the last foreground write).
            let drained = BG_CAPTURE.with(|bg| {
                bg.borrow_mut()
                    .as_mut()
                    .and_then(|state| state.drain_available().ok())
            });
            if let Some(drained) = drained {
                if !drained.is_empty() {
                    buffer.write_all(&drained)?;
                    capture_timing_note_thread(&drained, buffer.len());
                }
            }
            buffer.write_all(fitted)?;
            capture_timing_note_thread(fitted, buffer.len());
        }
        Ok::<(), std::io::Error>(())
    })?;
    if take < output.len() {
        return Err(dead_pipe_error());
    }
    Ok(())
}

/// `stdout_capture_write` with the SIGPIPE shape restored for
/// `ExecuteError` contexts: when the frame's stream reports a broken
/// pipe, the write is the element's SIGPIPE death
/// (`ExecuteError::BrokenPipe`, status 141), not a generic io failure —
/// the buffered frame could never fail before its writes learned to
/// stream (rubash#1237 item 4).
pub(in crate::executor) fn stdout_capture_write_mapped(output: &[u8]) -> Result<(), ExecuteError> {
    stdout_capture_write(output).map_err(|error| {
        if error.kind() == io::ErrorKind::BrokenPipe && active_capture_stream().is_some() {
            ExecuteError::BrokenPipe
        } else {
            ExecuteError::IoError(error)
        }
    })
}

/// Zero-based generation of the currently active capture scope (0 = first).
/// `FdTable::stdout_alias_generation` records this at dup time so a dup2'd
/// `Stdout` marker can resolve back to the buffer that was active then
/// (rubash#223).
pub(in crate::executor) fn stdout_capture_generation() -> usize {
    STDOUT_CAPTURE_PARKED.with(|parked| parked.borrow().len())
}

/// Write to the capture buffer of `generation` — the active one when it is
/// the current scope, the parked outer buffer while a nested capture owns
/// the active slot. A generation beyond every live scope (its reader is
/// gone, or the fd crossed onto a worker thread with its own capture
/// stack) falls back to the live resolution rather than dropping
/// (rubash#223).
pub(in crate::executor) fn write_stdout_capture_at_generation(
    output: &[u8],
    generation: usize,
) -> io::Result<()> {
    let parked_len = stdout_capture_generation();
    if generation == parked_len {
        return stdout_capture_write(output);
    }
    if generation < parked_len {
        // A parked frame that was armed with a pipeline stream has the
        // pipe as its destination (see stdout_capture_write): a dup2'd fd
        // holding this generation writes the pipe in write order, not
        // the parked copy (rubash#1237 item 4). The stream stack is
        // parked in parallel with the buffer stack, same index.
        let parked_stream =
            STDOUT_STREAM_PARKED.with(|parked| parked.borrow().get(generation).copied().flatten());
        if let Some(stream) = parked_stream {
            return write_capture_stream(stream, output);
        }
        return STDOUT_CAPTURE_PARKED.with(|parked| {
            if let Some(buffer) = parked.borrow_mut().get_mut(generation) {
                buffer.write_all(output)?;
            }
            Ok(())
        });
    }
    if stdout_capture_active() {
        stdout_capture_write(output)
    } else {
        write_stdout_bytes(output)
    }
}

/// niubash#345: write a shell-side pipeline producer's fd-1 bytes to the
/// next stage's OS pipe. A broken pipe means the downstream consumer closed
/// its read end — GNU's SIGPIPE — so the producing stage terminates with the
/// synthesized SIGPIPE status (141), matching `lingerer_sigpipe_status` and
/// the external-member contract. Any other IO error propagates normally.
pub(in crate::executor) fn write_pipeline_stream(
    handle: crate::fd::HANDLE,
    output: &[u8],
) -> Result<(), ExecuteError> {
    match crate::fd::write_all(handle, output) {
        Ok(()) => Ok(()),
        Err(error) if is_broken_pipe_error(&error) => Err(ExecuteError::BrokenPipe),
        Err(error) => Err(ExecuteError::IoError(error)),
    }
}

/// True when `path` names an existing FIFO. A FIFO open carries
/// rendezvous semantics — a blocking open returns only when the peer
/// side opens — so every throwaway probe/prepare open of a FIFO
/// consumes a pairing the one real open needs (GNU opens a redirect
/// target exactly once: redir.c do_redirection_internal). Windows has
/// no filesystem FIFO node type, but a WinuxCmd FIFO marker file
/// (rubash#1903) carries the same rendezvous contract through its
/// named-pipe bridge, so the marker answers true here and every
/// carve-out keyed on this predicate covers it.
pub(in crate::executor) fn redirect_path_is_fifo(path: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        return std::fs::metadata(path)
            .map(|meta| meta.file_type().is_fifo())
            .unwrap_or(false);
    }
    #[cfg(windows)]
    {
        return crate::winuxcmd_fifo::path_is_winuxcmd_fifo(path);
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        false
    }
}

/// The reject gate's `< word` validity probe (rubash#1820): a plain
/// `File::open` is validation-pure for regular files, but on a FIFO the
/// throwaway O_RDONLY open consumes the rendezvous pairing (and blocks
/// until a writer appears), so an existing FIFO validates through
/// access(2) — the same existence/permission verdict, no fd taken.
pub(in crate::executor) fn probe_input_redirect_gate(
    path: &std::path::Path,
) -> std::io::Result<()> {
    #[cfg(unix)]
    if redirect_path_is_fifo(path) {
        if let Some(error) = redirect_fifo_access_error(path, false) {
            return Err(error);
        }
        return Ok(());
    }
    // rubash#3777: the bind ladder opens a directory target with the
    // FILE_FLAG_BACKUP_SEMANTICS retry (open_redirect_input_file) so
    // the read itself can fail with EISDIR (read.def:911); the gate
    // must validate with the same opener, or every directory redirect
    // dies here with EACCES before the builtin ever runs.
    open_redirect_input_file(path).map(|_| ())
}

/// access(2) validation for a FIFO redirect target whose real open is
/// deferred to the bind phase (rubash#1820): proves existence and the
/// requested access without taking an fd, so no rendezvous pairing is
/// consumed. Returns the io error the corresponding open would have
/// surfaced, or None when access is granted.
#[cfg(unix)]
pub(in crate::executor) fn redirect_fifo_access_error(
    path: &std::path::Path,
    write: bool,
) -> Option<std::io::Error> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mode = if write { libc::W_OK } else { libc::R_OK };
    if unsafe { libc::access(c_path.as_ptr(), mode) } == 0 {
        None
    } else {
        Some(std::io::Error::last_os_error())
    }
}

/// Windows twin of the access(2) FIFO probe (rubash#1903): a marker
/// file validates by plain file opens, which never touch the named
/// pipe the rendezvous lives in.
#[cfg(windows)]
pub(in crate::executor) fn redirect_fifo_access_error(
    path: &std::path::Path,
    write: bool,
) -> Option<std::io::Error> {
    crate::winuxcmd_fifo::marker_access_error(path, write)
}

/// rubash#3286: anchor-backed FIFO validation for an output
/// redirect target, shared by the probe faces whose joined-path FIFO
/// check misses from a deleted cwd (probe_output_redirect and its
/// append twin, the compound prepared phase, the #1868 validation
/// walk). Some(verdict) only when the anchor applies and the operand
/// is an existing FIFO — the verdict is the anchor faccessat(W_OK),
/// which proves existence and write access without taking an fd, so
/// no rendezvous pairing is consumed (rubash#1820). None otherwise
/// (anchor N/A, missing target, non-FIFO, absolute operand), so the
/// caller falls through to its joined-path / plain-open path. The
/// verdict already carries the `<target>: <strerror>` path_error
/// shape. Available on all platforms; off Unix it is always None.
pub(in crate::executor) fn output_fifo_validation_via_anchor(
    executor: &Executor,
    redirect: Option<&crate::parser::Redirect>,
    target: &str,
) -> Option<std::io::Result<()>> {
    #[cfg(unix)]
    {
        let fs_operand = match redirect {
            Some(redirect) => executor.redirect_target_filesystem_path_for(redirect, target),
            None => executor.redirect_target_filesystem_path_for_write(target),
        };
        if !fs_operand.is_relative() {
            return None;
        }
        return executor
            .output_fifo_probe_via_anchor(&fs_operand)
            .map(|verdict| verdict.map_err(|e| crate::posix_errors::path_error(target, e)));
    }
    #[cfg(not(unix))]
    {
        let _ = (executor, redirect, target);
        None
    }
}

/// The setup walk's output probe (create/truncate side effect plus
/// error surfacing) with the rubash#1820 FIFO carve-out: on a FIFO the
/// create is a no-op whose blocking open consumes the bind open's
/// rendezvous pairing, so validate write access only — the bind phase
/// performs the one real open GNU performs.
pub(in crate::executor) fn probe_output_redirect(
    executor: &Executor,
    redirect: Option<&crate::parser::Redirect>,
    target: &str,
    clobber: bool,
) -> std::io::Result<()> {
    probe_output_redirect_file(executor, redirect, target, clobber).map(|_| ())
}

/// rubash#3828: File-returning twin of [`probe_output_redirect`].
/// Returns the probe's open for plain filesystem targets — the caller
/// keeps it as the entry's one open instead of re-opening at bind
/// time (GNU opens each redirect target exactly once per entry,
/// redir.c do_redirection_internal / redir_open; a target created
/// with a mode lacking owner-write — umask masking 0200 — fails a
/// second open with EACCES although the kernel-level single open
/// succeeds). Returns None for the FIFO/net carve-outs and for every
/// other special class (null / zero / full / random / fd-alias /
/// synthetic /proc): those opens are stand-ins or sinks the bind
/// must NOT adopt as the fd — the probe still runs for its error
/// surfacing, and the bind re-opens the class as today.
///
/// `redirect` is the node being probed: with it, the FIFO stat, the
/// anchor validation and the create open resolve the node's own
/// recorded transport spelling instead of the folded-string record
/// (rubash#3372 — the same rule the append twin
/// [`probe_output_redirect_append_file`] already follows).
pub(in crate::executor) fn probe_output_redirect_file(
    executor: &Executor,
    redirect: Option<&crate::parser::Redirect>,
    target: &str,
    clobber: bool,
) -> std::io::Result<Option<crate::fd::RedirectFile>> {
    // rubash#1967: a net target's probe must not connect — the probe
    // connection is dropped unwritten while the bind's own open
    // connects again, so the peer sees two connections where GNU's
    // do_redirections (redir.c do_redirection_internal) opens one.
    // Validate by resolution; the one real open performs the
    // connect and surfaces a refusal with the same diagnostic.
    if crate::special_paths::is_net_redirect_target(target) {
        executor
            .validate_net_redirect_target(target)
            .map_err(|e| crate::posix_errors::path_error(target, e))?;
        return Ok(None);
    }
    // rubash#4325: classify ONCE, ahead of the FIFO battery. Only a
    // filesystem-node class can name a filesystem FIFO: the registry
    // device classes (null / zero / full / entropy) and the synthetic
    // /proc and link spellings are opened through their device faces
    // by create_redirect_output_for below, never as filesystem names,
    // and this probe discards its File for every non-Filesystem class
    // anyway (see the `!Filesystem` arm). GNU redir.c redir_open
    // (redir.c:949) stats nothing outside noclobber, so the statx this
    // walk spent per redirected command was pure overhead: `:
    // >/dev/null` issued one statx("/dev/null") per iteration that no
    // branch consumed. FdAlias keeps the battery — /dev/fd/N and
    // /proc/self/fd/N resolve to the named descriptor, whose st_mode
    // IS S_IFIFO for a pipe, so that stat is a real classification,
    // not a device probe. The gate is the class whitelist, not a new
    // symptom check: the same predicate the File-retention decision
    // below already asked, asked first and reused.
    let class = crate::special_paths::classify_special_path(target);
    let filesystem_node = matches!(
        class,
        crate::special_paths::SpecialPathClass::Filesystem
            | crate::special_paths::SpecialPathClass::FdAlias(_)
    );
    if filesystem_node {
        #[cfg(any(unix, windows))]
        {
            let output_target = executor.redirect_output_path_target(target);
            // rubash#3372: the FIFO stat resolves the node's own recorded
            // transport spelling, like the create open below
            // (create_redirect_output_for) — a same-string sibling must
            // not steer this entry onto the wrong file.
            let path = executor.session_path(match redirect {
                Some(redirect) => {
                    executor.redirect_target_filesystem_path_for(redirect, &output_target)
                }
                None => crate::executor::path::shell_path_to_windows_for_write(
                    &output_target,
                    &executor.shell_state.env_vars,
                ),
            });
            if redirect_path_is_fifo(&path) {
                if let Some(error) = redirect_fifo_access_error(&path, true) {
                    return Err(crate::posix_errors::path_error(target, error));
                }
                return Ok(None);
            }
        }
    }
    // rubash#3286: the joined-path FIFO check above misses from a
    // deleted cwd (the joined spelling is dead by construction) —
    // when the anchor applies and names an existing FIFO, the probe's
    // verdict is the anchor faccessat, never an open (rubash#1820).
    // Some(Ok) lifts to Ok(None): a confirmed FIFO keeps no File, the
    // bind performs the one real open (rubash#1820 rendezvous).
    if let Some(verdict) = output_fifo_validation_via_anchor(executor, redirect, target) {
        return verdict.map(|_| None);
    }
    if !matches!(class, crate::special_paths::SpecialPathClass::Filesystem) {
        // Special class: run the create for its error surfacing
        // (a 0444-class synthetic /proc still refuses EACCES here)
        // but keep no File — the bind re-opens the class itself.
        return executor
            .create_redirect_output_for(redirect, target, clobber)
            .map(|_| None);
    }
    executor
        .create_redirect_output_for(redirect, target, clobber)
        .map(Some)
}

/// rubash#3828: Append-arm twin of [`probe_output_redirect_file`]
/// — same contract: Some(File) only for plain filesystem targets;
/// None for the FIFO/net carve-outs and every other special class
/// (the probe still runs for its error surfacing; the bind
/// re-opens the class as today). The open classifies through the
/// registry (Executor::open_append_target, rubash#1964).
///
/// `redirect` is the node being probed: with it, both opens (the FIFO
/// stat and the append open) resolve the node's own recorded transport
/// spelling instead of the plain string funnel (rubash#3372).
pub(in crate::executor) fn probe_output_redirect_append_file(
    executor: &Executor,
    redirect: Option<&crate::parser::Redirect>,
    target: &str,
) -> std::io::Result<Option<crate::fd::RedirectFile>> {
    // rubash#1967: net arm of the same carve-out as probe_output_redirect.
    if crate::special_paths::is_net_redirect_target(target) {
        executor
            .validate_net_redirect_target(target)
            .map_err(|e| crate::posix_errors::path_error(target, e))?;
        return Ok(None);
    }
    // rubash#4325: the output probe's class gate (see the twin above) —
    // only a filesystem-node class can name a filesystem FIFO; device,
    // synthetic /proc and synthetic-link spellings carry no FIFO. The
    // append open below classifies through the registry either way, so
    // the stat this walk skipped is pure syscall removal.
    let class = crate::special_paths::classify_special_path(target);
    let filesystem_node = matches!(
        class,
        crate::special_paths::SpecialPathClass::Filesystem
            | crate::special_paths::SpecialPathClass::FdAlias(_)
    );
    if filesystem_node {
        #[cfg(any(unix, windows))]
        {
            let path = executor.session_path(match redirect {
                Some(redirect) => executor.redirect_target_filesystem_path_for(redirect, target),
                None => crate::executor::path::shell_path_to_windows_for_write(
                    target,
                    &executor.shell_state.env_vars,
                ),
            });
            if redirect_path_is_fifo(&path) {
                if let Some(error) = redirect_fifo_access_error(&path, true) {
                    return Err(crate::posix_errors::path_error(target, error));
                }
                return Ok(None);
            }
        }
    }
    // rubash#3286: same deleted-cwd miss as probe_output_redirect —
    // the anchor faccessat is the probe's verdict here too. Some(Ok)
    // lifts to Ok(None): a confirmed FIFO keeps no File (rubash#1820).
    if let Some(verdict) = output_fifo_validation_via_anchor(executor, redirect, target) {
        return verdict.map(|_| None);
    }
    if !matches!(class, crate::special_paths::SpecialPathClass::Filesystem) {
        return executor
            .open_append_target_for(redirect, target)
            .map(|_| None)
            .map_err(|e| crate::posix_errors::path_error(target, e));
    }
    executor
        .open_append_target_for(redirect, target)
        .map(Some)
        .map_err(|e| crate::posix_errors::path_error(target, e))
}

/// Feed a spawned child's stdin pipe with the shell's virtual-stdin
/// payload (heredoc / here-string / FUNCTION_STDIN text materialized by
/// the in-process model). GNU has no such post-spawn feed: the element's
/// fd 0 IS the pipe or file (execute_cmd.c:2620 execute_pipeline binds
/// the fildes; redirections are applied inside the child by
/// do_redirection_internal), so a consumer that exits without reading
/// simply leaves the bytes in the pipe and its own exit status governs.
/// The feed is therefore a transport detail of this port, and its two
/// failure faces must not leak into the command's result:
///
/// - a broken pipe means the child closed stdin (in practice it already
///   exited) — the feed just ends, exactly like the writer-thread feed
///   sites swallow it (pipeline member spawn, background spawn);
/// - SIGPIPE is SIG_DFL process-wide (rubash#1333), so an unguarded
///   feed on a non-pipeline executor thread would kill the SHELL when
///   the child wins the exit race (`cmd <<< x` with a fast-exiting
///   `cmd`) — hold the scoped block across the write so the race can
///   only ever surface as the swallowed EPIPE above.
///
/// Any other io error is a genuine environment failure and propagates
/// (rubash#1822).
pub(in crate::executor) fn feed_child_stdin(
    stdin: &mut impl std::io::Write,
    payload: &[u8],
) -> Result<(), ExecuteError> {
    #[cfg(unix)]
    let _sigpipe_block = crate::signals::sigpipe_block_guard();
    match stdin.write_all(payload) {
        Ok(()) => Ok(()),
        Err(error) if is_broken_pipe_error(&error) => Ok(()),
        Err(error) => Err(ExecuteError::IoError(error)),
    }
}

/// True when a write failed because the read end of the pipe is gone —
/// Windows ERROR_BROKEN_PIPE (109) or a POSIX EPIPE.
pub(in crate::executor) fn is_broken_pipe_error(error: &std::io::Error) -> bool {
    if error.kind() == std::io::ErrorKind::BrokenPipe {
        return true;
    }
    #[cfg(windows)]
    {
        const ERROR_BROKEN_PIPE: i32 = 109;
        const ERROR_NO_DATA: i32 = 232;
        if let Some(code) = error.raw_os_error() {
            return code == ERROR_BROKEN_PIPE || code == ERROR_NO_DATA;
        }
    }
    #[cfg(unix)]
    {
        if let Some(code) = error.raw_os_error() {
            return code == 32; // EPIPE
        }
    }
    false
}

/// Begins thread-local stdout capture, returning the previous capture buffer
/// (if any) so callers can nest captures and restore afterwards. The
/// background-capture pipe state is saved alongside: a nested capture scope
/// is a fresh substitution pipe in GNU terms, so background children spawned
/// inside it bind to the inner scope's pipe, never the outer one's.
pub(in crate::executor) fn begin_stdout_capture() -> Option<Vec<u8>> {
    let previous = STDOUT_CAPTURE.with(|capture| {
        let previous = capture.borrow_mut().take();
        *capture.borrow_mut() = Some(Vec::new());
        previous
    });
    // Park a copy of the outer buffer for dup2'd fds still holding its
    // generation (rubash#223): their writes during this nested scope append
    // to the parked copy, and `restore_stdout_capture` merges it back.
    STDOUT_CAPTURE_PARKED.with(|parked| {
        parked
            .borrow_mut()
            .push(previous.clone().unwrap_or_default());
    });
    let saved_bg = BG_CAPTURE.with(|state| state.borrow_mut().take());
    BG_CAPTURE_SAVED.with(|saved| saved.borrow_mut().push(saved_bg));
    // niubash#345: a nested capture frame starts with no pipeline-pipe
    // target of its own; the enclosing frame's target is parked and comes
    // back in `restore_stdout_capture`.
    let enclosing_stream = STDOUT_CAPTURE_STREAM.with(|slot| slot.borrow_mut().take());
    STDOUT_STREAM_PARKED.with(|parked| parked.borrow_mut().push(enclosing_stream));
    // rubash#4445: a nested capture frame is not the pipe either —
    // park the enclosing frame's dead-pipe budget alongside its
    // stream target.
    let enclosing_budget = STDOUT_CAPTURE_BUDGET.with(|slot| slot.borrow_mut().take());
    STDOUT_CAPTURE_BUDGET_PARKED.with(|parked| parked.borrow_mut().push(enclosing_budget));
    previous
}

/// Ends thread-local stdout capture and returns the captured bytes. Any
/// background child still holding a capture write end is drained first —
/// read-to-EOF blocks until it exits, which is exactly what GNU's
/// substitution-pipe reader does (the parent's read completes only after
/// every async child that inherited fd 1 is gone).
pub(in crate::executor) fn take_stdout_capture() -> Vec<u8> {
    let mut buffer = STDOUT_CAPTURE.with(|capture| capture.borrow_mut().take().unwrap_or_default());
    let drained = BG_CAPTURE.with(|state| {
        let drained = state
            .borrow_mut()
            .as_mut()
            .map(BackgroundCapture::drain)
            .and_then(Result::ok)
            .unwrap_or_default();
        *state.borrow_mut() = None;
        drained
    });
    buffer.extend_from_slice(&drained);
    buffer
}

/// Restores a previously saved capture buffer (used after nested captures).
pub(in crate::executor) fn restore_stdout_capture(previous: Option<Vec<u8>>) {
    // Merge the parked outer-generation copy back (rubash#223): it began as
    // a clone of `previous` and only ever APPENDED (dup2'd fds writing
    // during the nested scope), so when it is a superset it carries the
    // nested scope's marker writes and becomes the restored active buffer.
    // An unrelated buffer (asymmetric begin/restore use) falls back to the
    // caller's `previous` unchanged.
    let parked = STDOUT_CAPTURE_PARKED.with(|parked| parked.borrow_mut().pop());
    let merged = match (previous, parked) {
        (Some(previous), Some(parked)) if parked.len() >= previous.len() => Some(parked),
        (previous, _) => previous,
    };
    STDOUT_CAPTURE.with(|capture| {
        *capture.borrow_mut() = merged;
    });
    let saved_bg = BG_CAPTURE_SAVED.with(|saved| saved.borrow_mut().pop().flatten());
    if let Some(state) = saved_bg {
        BG_CAPTURE.with(|state_slot| *state_slot.borrow_mut() = Some(state));
    }
    // niubash#345: reinstate the enclosing capture frame's pipeline-pipe
    // target (parallel to the buffer popped above).
    let enclosing_stream = STDOUT_STREAM_PARKED
        .with(|parked| parked.borrow_mut().pop())
        .flatten();
    STDOUT_CAPTURE_STREAM.with(|slot| *slot.borrow_mut() = enclosing_stream);
    // rubash#4445: reinstate the enclosing frame's dead-pipe budget
    // (parallel to the stream target above).
    let enclosing_budget = STDOUT_CAPTURE_BUDGET_PARKED
        .with(|parked| parked.borrow_mut().pop())
        .flatten();
    STDOUT_CAPTURE_BUDGET.with(|slot| *slot.borrow_mut() = enclosing_budget);
}

/// Runs `body` under a fresh thread-local stdout capture and returns the
/// captured bytes together with the body's result.
///
/// Command substitutions, process substitutions, and pipeline stages run
/// bodies on executors whose `stdout_capture` field only intercepts the
/// `write_default_stdout` path. Builtins that write the process stdout
/// directly (`write_stdout_bytes` / `write_global_stdout`) consult the
/// thread-local capture — which, when the substitution runs inside a
/// pipeline stage, belongs to the enclosing stage, leaking substitution
/// output into the stage's pipe (GNU subst.c command_substitute forks and
/// captures the fd itself). Installing a fresh capture for the body keeps
/// every write in the substitution's own output; the outer buffer is
/// restored afterwards.
pub(in crate::executor) fn capture_stdout<R>(body: impl FnOnce() -> R) -> (Vec<u8>, R) {
    let saved = begin_stdout_capture();
    let result = body();
    let captured = take_stdout_capture();
    restore_stdout_capture(saved);
    (captured, result)
}

/// niubash#345: `capture_stdout` for a shell-side pipeline producer. The
/// frame opened here carries `stream` as its fd-1 destination, so the body's
/// writes go to the next stage's OS pipe instead of the capture buffer; a
/// nested frame the body opens (an inner pipeline stage, a substitution)
/// still captures normally.
pub(in crate::executor) fn capture_stdout_streamed<R>(
    stream: Option<crate::fd::HANDLE>,
    body: impl FnOnce() -> R,
) -> (Vec<u8>, R) {
    let saved = begin_stdout_capture();
    set_capture_stream(stream);
    let result = body();
    let captured = take_stdout_capture();
    restore_stdout_capture(saved);
    (captured, result)
}

pub(crate) fn write_stderr_bytes(output: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    {
        return windows_raw_stdio::write_stderr(output);
    }

    #[cfg(not(windows))]
    {
        std::io::stderr().lock().write_all(output)
    }
}

fn trace_stdio_write(
    stream: &str,
    bytes: usize,
    write: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    // The trace switch is a debug env var fixed for the process lifetime,
    // so read it once. A raw getenv/std::env::var_os on every builtin
    // write was a visible per-iteration cost in loops that run a builtin
    // a few times per command (`while [ ... ]` -> execute_test_words ->
    // write_buffered_builtin_output -> here): each call took the
    // std::env lock and scanned the (potentially large) environment
    // (rubash#437). OnceLock collapses it to one relaxed load.
    static TRACE_ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let enabled = *TRACE_ENABLED.get_or_init(|| std::env::var_os("RUBASH_STDIO_TRACE").is_some());
    if !enabled {
        return write();
    }

    let start = std::time::Instant::now();
    let result = write();
    if bytes >= 1024 {
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        let _ = writeln!(
            std::io::stderr().lock(),
            "rubash_stdio_trace stream={stream} bytes={bytes} elapsed_ms={elapsed_ms:.1}"
        );
    }
    result
}

#[cfg(windows)]
mod windows_raw_stdio {
    use std::io;
    use std::ptr;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::WriteFile;
    use windows_sys::Win32::System::Console::{GetStdHandle, SetConsoleOutputCP};

    const CP_UTF8: u32 = 65001;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    const WRITE_CHUNK_SIZE: usize = 1024 * 1024;

    pub(super) fn write_stdout(output: &[u8]) -> io::Result<()> {
        write_handle(STD_OUTPUT_HANDLE, output)
    }

    pub(super) fn write_stderr(output: &[u8]) -> io::Result<()> {
        write_handle(STD_ERROR_HANDLE, output)
    }

    fn write_handle(std_handle: u32, mut output: &[u8]) -> io::Result<()> {
        if output.is_empty() {
            return Ok(());
        }

        let handle = unsafe { GetStdHandle(std_handle) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }

        unsafe {
            SetConsoleOutputCP(CP_UTF8);
        }

        while !output.is_empty() {
            let chunk_len = output.len().min(WRITE_CHUNK_SIZE);
            let mut written = 0u32;
            let ok = unsafe {
                WriteFile(
                    handle,
                    output.as_ptr().cast(),
                    chunk_len as u32,
                    &mut written,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write stdout bytes",
                ));
            }
            output = &output[written as usize..];
        }

        Ok(())
    }
}
