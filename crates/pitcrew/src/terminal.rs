//! The CLIs' own terminals on the dashboard, off unless asked for.
//!
//! Only `claude`, `codex` and `agy` can be started, from the configured path or
//! PATH, with no arguments, in the project folder. You sign in and type as you
//! would in any terminal; pitcrew passes bytes through and keeps none of them.

use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse as _, Response};
use futures_util::{SinkExt as _, StreamExt as _};
use pitcrew_core::config::BUILT_IN_CLIS;
use pitcrew_runners::probe::{find_program, locate};
use pitcrew_runners::process::looks_secret;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::commands;

/// Most terminals open at once.
const MOST: usize = 4;

/// What the terminal routes need.
pub(crate) struct Terminals {
    pub(crate) root: PathBuf,
    pub(crate) port: u16,
    open: AtomicUsize,
}

impl Terminals {
    pub(crate) fn new(root: PathBuf, port: u16) -> Self {
        Self {
            root,
            port,
            open: AtomicUsize::new(0),
        }
    }
}

/// The page, with the terminal library written into it so nothing is fetched.
pub(crate) async fn page() -> Html<String> {
    Html(
        include_str!("terminal.html")
            .replace("/*XTERM_CSS*/", include_str!("../assets/xterm/xterm.css"))
            .replace("/*XTERM_JS*/", include_str!("../assets/xterm/xterm.js"))
            .replace("/*FIT_JS*/", include_str!("../assets/xterm/addon-fit.js")),
    )
}

#[derive(Deserialize)]
pub(crate) struct Ask {
    cli: String,
}

#[derive(Deserialize)]
struct Resize {
    resize: (u16, u16),
}

/// Starts one CLI and joins it to the socket.
pub(crate) async fn socket(
    State(terminals): State<Arc<Terminals>>,
    Query(ask): Query<Ask>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    // Browsers always send this for a socket, and a page elsewhere can't fake it.
    let ours = [
        format!("http://127.0.0.1:{}", terminals.port),
        format!("http://localhost:{}", terminals.port),
    ];
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    if !origin.is_some_and(|o| ours.iter().any(|ok| ok == o)) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !BUILT_IN_CLIS.contains(&ask.cli.as_str()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    upgrade.on_upgrade(move |socket| serve(terminals, ask.cli, socket))
}

/// The command for `cli`, without anything that looks like a secret in its
/// environment, so it uses your sign-in as the workers do.
fn command(terminals: &Terminals, cli: &str) -> Result<CommandBuilder, String> {
    let config = commands::open(&terminals.root)
        .map_err(|e| format!("{e:#}"))?
        .1
        .config;
    let settings = config.runner(cli);
    let program = match &settings.path {
        Some(path) => locate(cli, Some(path)),
        None => find_program(cli, &terminals.root),
    }
    .ok_or_else(|| format!("{cli} was not found; install it or set runners.{cli}.path"))?;
    let mut command = CommandBuilder::new(program);
    command.cwd(&terminals.root);
    // Exactly this process's variables: by default the library mixes in the
    // registry's on Windows, which could point a CLI at another account.
    command.env_clear();
    for (name, value) in std::env::vars_os() {
        if !looks_secret(&name.to_string_lossy()) {
            command.env(&name, &value);
        }
    }
    command.env("TERM", "xterm-256color");
    for (name, value) in &settings.env {
        command.env(name, value);
    }
    Ok(command)
}

/// A started program and the ways to reach it.
struct Running {
    master: Box<dyn MasterPty + Send>,
    input: std::sync::mpsc::Sender<Vec<u8>>,
    output: mpsc::Receiver<Vec<u8>>,
    exited: mpsc::Receiver<()>,
    killer: Box<dyn portable_pty::ChildKiller + Send + Sync>,
}

fn start(command: CommandBuilder) -> Result<Running, String> {
    let say = |e: &dyn std::fmt::Display| format!("the terminal couldn't start: {e}");
    let size = PtySize {
        rows: 24,
        cols: 80,
        pixel_width: 0,
        pixel_height: 0,
    };
    let pair = native_pty_system().openpty(size).map_err(|e| say(&e))?;
    let mut child = pair.slave.spawn_command(command).map_err(|e| say(&e))?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|e| say(&e))?;
    let mut writer = pair.master.take_writer().map_err(|e| say(&e))?;
    let killer = child.clone_killer();
    let (out, output) = mpsc::channel(64);
    let (input, typed) = std::sync::mpsc::channel::<Vec<u8>>();
    let (done, exited) = mpsc::channel(1);
    // The terminal's ends block, so each has a thread of its own.
    std::thread::spawn(move || {
        let mut chunk = [0_u8; 4096];
        while let Ok(n) = reader.read(&mut chunk) {
            let bytes = chunk.get(..n).unwrap_or_default().to_vec();
            if n == 0 || out.blocking_send(bytes).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        for bytes in typed {
            if writer
                .write_all(&bytes)
                .and_then(|()| writer.flush())
                .is_err()
            {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        // However it ends, the page is told.
        let _ = child.wait();
        let _ = done.blocking_send(());
    });
    Ok(Running {
        master: pair.master,
        input,
        output,
        exited,
        killer,
    })
}

async fn serve(terminals: Arc<Terminals>, cli: String, socket: WebSocket) {
    let (mut to_page, mut from_page) = socket.split();
    let started = if terminals.open.fetch_add(1, Ordering::SeqCst) < MOST {
        command(&terminals, &cli).and_then(start)
    } else {
        Err(format!("{MOST} terminals are already open; close one"))
    };
    match started {
        Err(why) => {
            // The page may already be gone.
            let _ = to_page
                .send(Message::Binary(format!("{why}\r\n").into()))
                .await;
        }
        Ok(mut running) => {
            loop {
                tokio::select! {
                    Some(bytes) = running.output.recv() => {
                        if to_page.send(Message::Binary(bytes.into())).await.is_err() {
                            break;
                        }
                    }
                    _ = running.exited.recv() => break,
                    message = from_page.next() => match message {
                        Some(Ok(Message::Binary(bytes))) => {
                            if running.input.send(bytes.to_vec()).is_err() {
                                break;
                            }
                        }
                        Some(Ok(Message::Text(text))) => {
                            if let Ok(Resize { resize: (cols, rows) }) = serde_json::from_str(&text) {
                                let size = PtySize {
                                    rows: rows.clamp(1, 500),
                                    cols: cols.clamp(1, 1000),
                                    pixel_width: 0,
                                    pixel_height: 0,
                                };
                                // A wrong size only looks odd.
                                let _ = running.master.resize(size);
                            }
                        }
                        Some(Ok(_)) => {}
                        _ => break,
                    },
                }
            }
            // Fails if it has already ended.
            let _ = running.killer.kill();
        }
    }
    let _ = to_page.close().await;
    terminals.open.fetch_sub(1, Ordering::SeqCst);
}
