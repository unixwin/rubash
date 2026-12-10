//! rubash#4482: reading from a connected `/dev/udp/host/port` fd used the
//! byte-wise `read_some(handle, 1)` loop in `FdTable::read_file_bytes`. On
//! Windows Winsock, `recv` on a `SOCK_DGRAM` socket with a buffer smaller than
//! the incoming datagram fails with `WSAEMSGSIZE` (`Message too long`) and
//! discards the entire datagram; on POSIX it silently truncates every byte
//! after the first.
//!
//! The fix buffers full datagrams (up to 65536 bytes per `recv`) on the
//! `FileFd` open-file-description object for `/dev/udp/...` sockets and serves
//! bytes from that buffer until drained, keeping overage bytes across
//! consecutive `read` calls while leaving `/dev/tcp` untouched.

use std::net::UdpSocket;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn run_c(script: &str) -> (String, String, Option<i32>) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rubash"));
    cmd.args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn rubash");
    let deadline = Instant::now() + Duration::from_secs(25);
    let status = loop {
        match child.try_wait().expect("poll child") {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("rubash timed out after 25s");
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    let output = child.wait_with_output().expect("collect output");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        status.code(),
    )
}

#[test]
fn issue4482_devudp_read_echo_line_round_trips() {
    let server_sock = UdpSocket::bind("127.0.0.1:0").expect("bind udp echo server");
    let port = server_sock.local_addr().expect("local addr").port();
    server_sock
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set timeout");
    let server = std::thread::spawn(move || {
        let mut buf = [0u8; 256];
        let (n, peer) = server_sock.recv_from(&mut buf).expect("recv udp request");
        server_sock
            .send_to(&buf[..n], peer)
            .expect("send udp echo");
    });

    let script = format!(
        "exec 3<>/dev/udp/127.0.0.1/{port}\n\
         printf 'udp-ping\\n' >&3\n\
         read -t 5 reply <&3\n\
         rc=$?\n\
         exec 3<&- 3>&-\n\
         printf 'rc=%d reply=[%s]\\n' \"$rc\" \"$reply\"\n"
    );
    let (stdout, stderr, code) = run_c(&script);
    server.join().expect("server thread");
    assert_eq!(code, Some(0), "stderr:\n{stderr}");
    assert_eq!(stdout, "rc=0 reply=[udp-ping]\n", "stderr:\n{stderr}");
    assert_eq!(stderr, "", "stderr:\n{stderr}");
}

#[test]
fn issue4482_devudp_read_exact_count_without_newline() {
    let server_sock = UdpSocket::bind("127.0.0.1:0").expect("bind udp echo server");
    let port = server_sock.local_addr().expect("local addr").port();
    server_sock
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set timeout");
    let server = std::thread::spawn(move || {
        let mut buf = [0u8; 256];
        let (n, peer) = server_sock.recv_from(&mut buf).expect("recv udp request");
        server_sock
            .send_to(&buf[..n], peer)
            .expect("send udp echo");
    });

    let script = format!(
        "exec 3<>/dev/udp/127.0.0.1/{port}\n\
         printf 'udp-ping' >&3\n\
         read -t 5 -n 8 reply <&3\n\
         rc=$?\n\
         exec 3<&- 3>&-\n\
         printf 'rc=%d reply=[%s]\\n' \"$rc\" \"$reply\"\n"
    );
    let (stdout, stderr, code) = run_c(&script);
    server.join().expect("server thread");
    assert_eq!(code, Some(0), "stderr:\n{stderr}");
    assert_eq!(stdout, "rc=0 reply=[udp-ping]\n", "stderr:\n{stderr}");
    assert_eq!(stderr, "", "stderr:\n{stderr}");
}

#[test]
fn issue4482_devudp_read_multiline_datagram_preserves_overage() {
    let server_sock = UdpSocket::bind("127.0.0.1:0").expect("bind udp server");
    let port = server_sock.local_addr().expect("local addr").port();
    server_sock
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set timeout");
    let server = std::thread::spawn(move || {
        let mut buf = [0u8; 64];
        let (_n, peer) = server_sock.recv_from(&mut buf).expect("recv trigger");
        server_sock
            .send_to(b"first-line\nsecond-line\n", peer)
            .expect("send multiline datagram");
    });

    let script = format!(
        "exec 3<>/dev/udp/127.0.0.1/{port}\n\
         printf 'go' >&3\n\
         read -t 5 a <&3\n\
         r1=$?\n\
         read -t 5 b <&3\n\
         r2=$?\n\
         exec 3<&- 3>&-\n\
         printf 'r1=%d a=[%s] r2=%d b=[%s]\\n' \"$r1\" \"$a\" \"$r2\" \"$b\"\n"
    );
    let (stdout, stderr, code) = run_c(&script);
    server.join().expect("server thread");
    assert_eq!(code, Some(0), "stderr:\n{stderr}");
    assert_eq!(
        stdout,
        "r1=0 a=[first-line] r2=0 b=[second-line]\n",
        "stderr:\n{stderr}"
    );
    assert_eq!(stderr, "", "stderr:\n{stderr}");
}

#[test]
fn issue4482_devudp_read_without_newline_keeps_full_datagram_on_timeout() {
    let server_sock = UdpSocket::bind("127.0.0.1:0").expect("bind udp echo server");
    let port = server_sock.local_addr().expect("local addr").port();
    server_sock
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set timeout");
    let server = std::thread::spawn(move || {
        let mut buf = [0u8; 256];
        let (n, peer) = server_sock.recv_from(&mut buf).expect("recv udp request");
        server_sock
            .send_to(&buf[..n], peer)
            .expect("send udp echo");
    });

    let script = format!(
        "exec 3<>/dev/udp/127.0.0.1/{port}\n\
         printf 'udp-ping' >&3\n\
         read -t 1 reply <&3\n\
         rc=$?\n\
         exec 3<&- 3>&-\n\
         printf 'rc=%d reply=[%s]\\n' \"$rc\" \"$reply\"\n"
    );
    let (stdout, stderr, code) = run_c(&script);
    server.join().expect("server thread");
    assert_eq!(code, Some(0), "stderr:\n{stderr}");
    assert_eq!(stdout, "rc=142 reply=[udp-ping]\n", "stderr:\n{stderr}");
    assert_eq!(stderr, "", "stderr:\n{stderr}");
}
