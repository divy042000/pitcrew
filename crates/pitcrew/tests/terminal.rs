//! The dashboard's terminals. `git` stands in for a CLI: it prints and exits.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use pitcrew::dashboard::Dashboard;
use pitcrew_runners::probe::find_program;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

/// A project whose `codex` is git, and a served dashboard.
async fn serve(terminals: bool) -> (tempfile::TempDir, String, String) {
    let here = std::env::current_dir().unwrap();
    let git = find_program("git", &here).unwrap();
    let git = git.to_string_lossy().replace('\\', "/");
    let config = format!("[runners.codex]\npath = \"{git}\"\n");
    let (dir, _jobs) = common::project(&config, Vec::new());
    let dashboard = Dashboard::bind_with(dir.path().to_path_buf(), 0, terminals)
        .await
        .unwrap();
    let address = dashboard.address().unwrap().to_string();
    let token = dashboard.url().split_once("token=").unwrap().1.to_string();
    tokio::spawn(dashboard.serve());
    (dir, address, token)
}

async fn get(address: &str, path: &str) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nhost: {address}\r\nconnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut text = String::new();
    stream.read_to_string(&mut text).await.unwrap();
    text
}

#[tokio::test]
async fn terminals_are_off_unless_asked_for() {
    let (_dir, address, token) = serve(false).await;
    let page = get(&address, &format!("/terminal?token={token}")).await;
    assert!(page.starts_with("HTTP/1.1 404"), "{page}");
}

#[tokio::test]
async fn the_page_needs_the_token_and_carries_its_own_library() {
    let (_dir, address, token) = serve(true).await;
    let refused = get(&address, "/terminal?token=wrong").await;
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    let page = get(&address, &format!("/terminal?token={token}")).await;
    assert!(page.starts_with("HTTP/1.1 200"));
    assert!(!page.contains("/*XTERM_JS*/") && !page.contains("<script src"));
}

#[tokio::test]
async fn only_this_page_may_start_only_a_known_cli_and_sees_what_it_prints() {
    let (_dir, address, token) = serve(true).await;
    let open = async |cli: &str, origin: Option<&str>| {
        let url = format!("ws://{address}/terminal/ws?token={token}&cli={cli}");
        let mut request = url.into_client_request().unwrap();
        if let Some(origin) = origin {
            request
                .headers_mut()
                .insert("origin", origin.parse().unwrap());
        }
        tokio_tungstenite::connect_async(request).await
    };
    let ours = format!("http://{address}");
    assert!(open("codex", None).await.is_err());
    assert!(open("codex", Some("http://evil.example")).await.is_err());
    assert!(open("sh", Some(&ours)).await.is_err());

    let (mut socket, _) = open("codex", Some(&ours)).await.unwrap();
    let mut seen = String::new();
    let read = async {
        while let Some(Ok(message)) = socket.next().await {
            if let Message::Binary(bytes) = message {
                seen.push_str(&String::from_utf8_lossy(&bytes));
                // Windows' terminal waits to be told where the cursor is.
                if seen.contains("\u{1b}[6n") && !seen.contains("usage") {
                    let answer = Message::Binary("\u{1b}[1;1R".into());
                    socket.send(answer).await.unwrap();
                }
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), read)
        .await
        .unwrap();
    assert!(seen.contains("usage"), "{seen:?}");
}
