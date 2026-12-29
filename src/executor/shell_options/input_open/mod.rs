use super::*;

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
        io::Error::other("No such device or address")
    }
}

pub(super) fn open_redirect_input_file(path: &std::path::Path) -> io::Result<File> {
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
                return Self::zero_device_file(target).map(crate::fd::RedirectFile::from);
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
                return Self::random_device_file(target).map(crate::fd::RedirectFile::from);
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
                let res = {
                    let (cwd_forms, root_forms) = self.proc_link_forms();
                    crate::special_paths::synthetic_link_target(
                        target,
                        Some(&cwd_forms),
                        Some(&root_forms),
                    )
                };
                match res {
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
            // rubash#4470: `<> /dev/tty` — the open is O_RDWR on the
            // controlling terminal. Windows: with no controlling
            // terminal, ENXIO (GNU open("/dev/tty") with no ctty); with
            // one, the probe takes the console's input half exactly like
            // the CON arm below (the real bind splits CONIN$/CONOUT$
            // through FileFd::open_readwrite_pair). Unix falls through
            // to the native device open, whose ENXIO the kernel owns.
            #[cfg(windows)]
            SpecialPathClass::ControllingTerminal => {
                if crate::fd::controlling_terminal_missing() {
                    // Raw: this face's contract — callers apply
                    // posix_errors::path_error once.
                    return Err(enxio_error());
                }
                return File::open("CONIN$").map(crate::fd::RedirectFile::from);
            }
            #[cfg(not(windows))]
            SpecialPathClass::ControllingTerminal => {}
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
            .truncate(false)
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
            return Some(Self::zero_device_file(target).map(crate::fd::RedirectFile::from));
        }
        // niubash#758: the entropy devices read as an unbounded
        // CSPRNG stream — the pump-fed random source (a real handle,
        // like the zero source). On Unix the construction is
        // equivalent to opening the real device.
        if crate::special_paths::is_random_device(target) {
            return Some(Self::random_device_file(target).map(crate::fd::RedirectFile::from));
        }
        // rubash#4470: `< /dev/tty` with no controlling terminal fails
        // ENXIO — GNU's open("/dev/tty") resolves the process's
        // controlling-terminal association and fails
        // `No such device or address` when there is none. Without this
        // gate the CON mapping bound the Windows console and a reader
        // blocked forever on the console input buffer.
        if crate::special_paths::is_controlling_terminal_device(target)
            && crate::fd::controlling_terminal_missing()
        {
            return Some(Err(crate::posix_errors::path_error(target, enxio_error())));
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
                    .map_err(|_| io::Error::other("failed to materialize input"))?;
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
}

mod fd_alias;
