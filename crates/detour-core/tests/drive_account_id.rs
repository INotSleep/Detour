//! A drive sign-in kept before ids were learns its account's id from the drive, once.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use detour_core::drive::{DriveLogin, Provider};
use detour_core::store::Store;

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("detour-{tag}-{}", detour_core::new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

static ASKED: AtomicUsize = AtomicUsize::new(0);

/// Dropbox's API, answering who the account is.
fn dropbox_api() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            // The whole request, its body too: closed with some of it unread, Windows resets the
            // connection and the answer is lost.
            let (mut req, mut buf) = (String::new(), [0u8; 4096]);
            let whole = |r: &str| r.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                let length = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:")?.trim().parse().ok());
                body.len() >= length.unwrap_or(0)
            });
            while !whole(&req) {
                match s.read(&mut buf) {
                    Ok(n) if n > 0 => req.push_str(&String::from_utf8_lossy(&buf[..n])),
                    _ => break,
                }
            }
            if req.starts_with("POST /2/users/get_current_account") && req.contains("Bearer tok") {
                ASKED.fetch_add(1, Ordering::SeqCst);
                let body = r#"{"account_id":"dbid:personal","email":"me@example.com","name":{"display_name":"Me"}}"#;
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            } else {
                let _ = write!(s, "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn an_old_sign_in_learns_its_id_once() {
    // SAFETY: this test binary has this one test; nothing else reads the environment meanwhile.
    unsafe { std::env::set_var("DETOUR_DROPBOX_API", dropbox_api()) };
    let mut s = Store::open(temp_dir("learn-id"));
    s.create("m").unwrap();
    s.set_drive_login(DriveLogin { provider: Provider::Dropbox, account: "me@example.com".into(), id: None, access_token: "tok".into(), expires_at: i64::MAX / 2, refresh_token: None }).unwrap();
    let store = Mutex::new(s);

    detour_core::drive::auth::learn_id(&store, Provider::Dropbox, Some("me@example.com"), "tok").await;
    let login = store.lock().unwrap().drive_login(Provider::Dropbox, Some("me@example.com")).unwrap().unwrap();
    assert_eq!((login.account.as_str(), login.id.as_deref(), login.access_token.as_str()), ("me@example.com", Some("dbid:personal"), "tok"));

    // Known now: not asked again.
    detour_core::drive::auth::learn_id(&store, Provider::Dropbox, Some("me@example.com"), "tok").await;
    assert_eq!(ASKED.load(Ordering::SeqCst), 1);
}
