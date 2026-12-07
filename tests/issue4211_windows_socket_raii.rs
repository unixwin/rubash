//! rubash#4211 item 2: on Windows, /dev/tcp and /dev/udp redirects
//! wrapped the Winsock SOCKET in `std::fs::File`
//! (`File::from_raw_handle(stream.into_raw_socket() as _)`), so
//! `File::drop` ran `CloseHandle` on a SOCKET instead of
//! `closesocket`. That violates the Winsock contract and leaks or
//! corrupts user-mode socket state under non-IFS LSPs (proxy/VPN/
//! security drivers). The fix routes every redirect-opened handle
//! through `crate::fd::RedirectFile`, whose socket arm owns an
//! `OwnedSocket` (RAII `closesocket`) and whose fd-table entry sets
//! `FileFd::is_socket` so dup/close dispatch to
//! `WSADuplicateSocket`/`closesocket`.
//!
//! GNU anchors: redir.c:660 redir_open routes /dev/tcp|udp through
//! netopen (lib/sh/netopen.c:282), producing ONE ordinary
//! descriptor; execute_cmd.c redirection apply/undo and redir.c
//! close_redir treat it like any other fd — dup2 rides the same
//! descriptor machinery and close releases it once. The pins below
//! exercise exactly the paths that hold a SOCKET: open, write,
//! read, fd-dup (`4>&3`), and close (`3<&-`), plus an open/close
//! loop that would surface a leaked socket as eventual resource
//! exhaustion on an LSP host.
//!
//! Status: on master the pre-fix build passes most of these shapes
//! on IFS Winsock too (CloseHandle is *tolerated* there), so the
//! unit tests in src/fd/windows_impl.rs carry the hard assertion
//! (closesocket must run: re-closesocket reports WSAENOTSOCK).
//! These cells pin the end-to-end contract every implementation
//! must keep: the socket fd behaves identically before and after
//! the ownership change.

use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Bounded `-c` runner (poll + kill past the deadline, then drain).
fn run_c(script: &str) -> (String, String, Option<i32>) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rubash"));
    cmd.args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn rubash");
    let deadline = Instant::now() + Duration::from_secs(25);
    let status = loop {
        match child.try_wait().expect("poll rubash") {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                panic!("rubash did not exit within 25s");
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let mut stdout = String::new();
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_string(&mut stdout);
    }
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    (stdout, stderr, status.code())
}

/// One-shot loopback server: accepts one connection, reads the
/// request, replies with a fixed response, closes.
fn start_tcp_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind tcp server");
    let port = listener.local_addr().expect("local addr").port();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(b"HTTP/1.0 200 OK\r\n\r\nhello-body");
            let _ = stream.flush();
        }
    });
    port
}

/// The core cell: open a /dev/tcp fd, write, read the reply, then
/// close both directions (`exec 3<&- 3>&-`). The close must run
/// `closesocket` — on the pre-fix build the SOCKET went through
/// `CloseHandle`, which is the leak this issue tracks.
#[test]
fn issue4211_devtcp_fd_open_write_read_close() {
    let port = start_tcp_server();
    let (stdout, stderr, code) = run_c(&format!(
        "exec 3<>/dev/tcp/127.0.0.1/{port}\n\
         printf 'GET /hello.txt HTTP/1.0\\r\\n\\r\\n' >&3\n\
         read -r first <&3\n\
         exec 3<&- 3>&-\n\
         echo \"first:[$first]\"\n"
    ));
    assert_eq!(code, Some(0), "stderr:\n{stderr}");
    assert!(
        stdout.starts_with("first:[HTTP/1.0 200 OK"),
        "stdout: {stdout:?}"
    );
}

/// Socket fds dup like any other descriptor (redir.c dup2 path on
/// the file descriptor table): `exec 4>&3` must run the socket-
/// aware duplicate (WSADuplicateSocket on Windows), and the dup
/// stays usable after the original slot closes.
#[test]
fn issue4211_devtcp_fd_dup_survives_original_close() {
    let port = start_tcp_server();
    let (stdout, stderr, code) = run_c(&format!(
        "exec 3<>/dev/tcp/127.0.0.1/{port}\n\
         exec 4>&3\n\
         exec 3<&- 3>&-\n\
         printf 'GET /hello.txt HTTP/1.0\\r\\n\\r\\n' >&4\n\
         read -r first <&4\n\
         exec 4<&- 4>&-\n\
         echo \"first:[$first]\"\n"
    ));
    assert_eq!(code, Some(0), "stderr:\n{stderr}");
    assert!(
        stdout.starts_with("first:[HTTP/1.0 200 OK"),
        "stdout: {stdout:?}"
    );
}

/// Repeated open/close cycles on the same slot. GNU releases the
/// descriptor on each `exec 3<&-`; a socket leaked through
/// CloseHandle would still occupy a Winsock slot, so the loop pins
/// that close actually releases the socket for reuse.
#[test]
fn issue4211_devtcp_open_close_loop_releases_socket() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind tcp server");
    let port = listener.local_addr().expect("local addr").port();
    std::thread::spawn(move || {
        for _ in 0..8 {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.write_all(b"ok\n");
                let _ = stream.flush();
            }
        }
    });
    let (stdout, stderr, code) = run_c(&format!(
        "for i in 1 2 3 4 5 6 7 8; do\n\
           exec 3<>/dev/tcp/127.0.0.1/{port}\n\
           read -r line <&3\n\
           exec 3<&- 3>&-\n\
         done\n\
         echo \"last:[$line]\"\n"
    ));
    assert_eq!(code, Some(0), "stderr:\n{stderr}");
    assert_eq!(stdout, "last:[ok]\n", "stderr:\n{stderr}");
}

/// /dev/udp: the datagram write rides a connected UDP socket, and
/// closing the slot must release it through closesocket just like
/// the TCP face.
#[test]
fn issue4211_devudp_fd_send_and_close() {
    let socket = UdpSocket::bind("127.0.0.1:0").expect("bind udp listener");
    let port = socket.local_addr().expect("local addr").port();
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set timeout");
    let (stdout, stderr, code) = run_c(&format!(
        "exec 3<>/dev/udp/127.0.0.1/{port}\n\
         printf 'ping-udp\\n' >&3\n\
         exec 3<&- 3>&-\n\
         echo \"rc:$?\"\n"
    ));
    assert_eq!(code, Some(0), "stderr:\n{stderr}");
    assert_eq!(stdout, "rc:0\n", "stderr:\n{stderr}");
    let mut buf = [0u8; 64];
    let (n, _peer) = socket
        .recv_from(&mut buf)
        .expect("no datagram arrived for the /dev/udp write");
    assert_eq!(&buf[..n], b"ping-udp\n");
}
