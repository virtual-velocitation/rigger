//! A listener that answers with one canned reply, shared by the servers crate's probe tests and the
//! root suites.

/// A loopback listener answering every connection with `reply`, once it has read what was asked;
/// returns its port.
pub fn serve_reply(reply: impl Into<Vec<u8>>) -> u16 {
    use std::io::{Read, Write};

    let reply = reply.into();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let _ = s.read(&mut [0; 1024]);
            let _ = s.write_all(&reply);
        }
    });
    port
}
