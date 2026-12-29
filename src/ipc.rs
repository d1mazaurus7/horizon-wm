use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixListener,
    path::PathBuf,
    sync::mpsc,
};

use calloop::channel as calloop_channel;
use tracing::{error, info, warn};

/// Commands accepted over the Horizon-WM Unix socket IPC.
#[derive(Debug, Clone)]
pub enum IpcCommand {
    LauncherToggle,
    LauncherOpen,
    LauncherClose,
    WallpapersToggle,
    WallpapersOpen,
    WallpapersClose,
    ModeTiling,
    ModeCanvas,
    ModeToggle,
    OverviewToggle,
    OverviewOpen,
    OverviewClose,
    Overview3dToggle,
    Overview2d,
    ReloadConfig,
    Spawn(String),
    Ping,
}

pub struct IpcRequest {
    pub command: IpcCommand,
    pub reply_tx: mpsc::Sender<String>,
}

/// Returns the default IPC socket path (`$XDG_RUNTIME_DIR/horizon-ipc.sock` or `/tmp/horizon-ipc.sock`).
pub fn socket_path() -> PathBuf {
    if let Some(dir) = env::var_os("XDG_RUNTIME_DIR") {
        PathBuf::from(dir).join("horizon-ipc.sock")
    } else {
        PathBuf::from("/tmp/horizon-ipc.sock")
    }
}

/// Starts the Unix socket IPC listener thread and returns a `calloop` channel receiver.
pub fn start_ipc_server() -> Option<(PathBuf, calloop_channel::Channel<IpcRequest>)> {
    let path = socket_path();
    if path.exists() {
        let _ = fs::remove_file(&path);
    }

    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(err) => {
            error!(path = %path.display(), error = %err, "Failed to bind IPC Unix socket");
            return None;
        }
    };

    info!(path = %path.display(), "Horizon-WM IPC socket listening");
    let (tx, rx) = calloop_channel::channel::<IpcRequest>();

    std::thread::Builder::new()
        .name("horizon-ipc".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let mut stream = match stream {
                    Ok(s) => s,
                    Err(err) => {
                        warn!(error = %err, "IPC accept error");
                        continue;
                    }
                };

                let mut reader = BufReader::new(match stream.try_clone() {
                    Ok(s) => s,
                    Err(_) => continue,
                });
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    continue;
                }

                let response = match parse_command(&line) {
                    Some(cmd) => {
                        let (reply_tx, reply_rx) = mpsc::channel();
                        if tx
                            .send(IpcRequest {
                                command: cmd,
                                reply_tx,
                            })
                            .is_err()
                        {
                            "error: compositor shutting down".to_string()
                        } else {
                            reply_rx
                                .recv_timeout(std::time::Duration::from_secs(2))
                                .unwrap_or_else(|_| "error: timeout".to_string())
                        }
                    }
                    None => format!("error: unknown command '{}'", line.trim()),
                };

                let _ = writeln!(stream, "{response}");
            }
        })
        .ok();

    Some((path, rx))
}

fn parse_command(raw: &str) -> Option<IpcCommand> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let head = parts.next()?.to_ascii_lowercase();
    let rest = parts.next().unwrap_or("").trim();

    match head.as_str() {
        "ping" => Some(IpcCommand::Ping),
        "launcher" => match rest.to_ascii_lowercase().as_str() {
            "" | "toggle" => Some(IpcCommand::LauncherToggle),
            "open" | "show" => Some(IpcCommand::LauncherOpen),
            "close" | "hide" => Some(IpcCommand::LauncherClose),
            _ => None,
        },
        "wallpapers" | "wallpaper" | "spawn-wallpapers" | "spawn_wallpapers" => {
            match rest.to_ascii_lowercase().as_str() {
                "" | "toggle" => Some(IpcCommand::WallpapersToggle),
                "open" | "show" => Some(IpcCommand::WallpapersOpen),
                "close" | "hide" => Some(IpcCommand::WallpapersClose),
                _ => None,
            }
        }
        "mode" => match rest.to_ascii_lowercase().as_str() {
            "tiling" => Some(IpcCommand::ModeTiling),
            "canvas" => Some(IpcCommand::ModeCanvas),
            "toggle" => Some(IpcCommand::ModeToggle),
            _ => None,
        },
        "change-mode-tiling" | "change_mode_tiling" => Some(IpcCommand::ModeTiling),
        "change-mode-canvas" | "change_mode_canvas" => Some(IpcCommand::ModeCanvas),
        "change-mode-toggle" | "change_mode_toggle" => Some(IpcCommand::ModeToggle),
        "overview" | "spawn-overview" | "spawn_overview" => match rest.to_ascii_lowercase().as_str() {
            "" | "toggle" => Some(IpcCommand::OverviewToggle),
            "open" | "show" => Some(IpcCommand::OverviewOpen),
            "close" | "hide" => Some(IpcCommand::OverviewClose),
            "3d" | "3d-toggle" | "3d_toggle" | "toggle-3d" | "toggle_3d" => {
                Some(IpcCommand::Overview3dToggle)
            }
            "2d" => Some(IpcCommand::Overview2d),
            _ => None,
        },
        "overview-toggle" | "overview_toggle" => Some(IpcCommand::OverviewToggle),
        "overview-3d" | "overview_3d" => Some(IpcCommand::Overview3dToggle),
        "reload-config" | "reload_config" | "reload" => Some(IpcCommand::ReloadConfig),
        "spawn" if !rest.is_empty() => Some(IpcCommand::Spawn(rest.to_string())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_change_mode_ipc_commands() {
        assert!(matches!(parse_command("change-mode-tiling"), Some(IpcCommand::ModeTiling)));
        assert!(matches!(parse_command("change-mode-canvas"), Some(IpcCommand::ModeCanvas)));
        assert!(matches!(parse_command("change-mode-toggle"), Some(IpcCommand::ModeToggle)));
        assert!(matches!(parse_command("mode tiling"), Some(IpcCommand::ModeTiling)));
        assert!(matches!(parse_command("mode canvas"), Some(IpcCommand::ModeCanvas)));
        assert!(matches!(parse_command("mode toggle"), Some(IpcCommand::ModeToggle)));
        assert!(matches!(parse_command("wallpapers"), Some(IpcCommand::WallpapersToggle)));
        assert!(matches!(parse_command("wallpapers open"), Some(IpcCommand::WallpapersOpen)));
        assert!(matches!(parse_command("wallpapers close"), Some(IpcCommand::WallpapersClose)));
        assert!(matches!(parse_command("spawn-wallpapers"), Some(IpcCommand::WallpapersToggle)));
        assert!(matches!(parse_command("overview"), Some(IpcCommand::OverviewToggle)));
        assert!(matches!(parse_command("spawn-overview"), Some(IpcCommand::OverviewToggle)));
        assert!(matches!(parse_command("spawn-overview 3d"), Some(IpcCommand::Overview3dToggle)));
        assert!(matches!(parse_command("overview toggle"), Some(IpcCommand::OverviewToggle)));
        assert!(matches!(parse_command("overview open"), Some(IpcCommand::OverviewOpen)));
        assert!(matches!(parse_command("overview close"), Some(IpcCommand::OverviewClose)));
        assert!(matches!(parse_command("overview 3d"), Some(IpcCommand::Overview3dToggle)));
        assert!(matches!(parse_command("overview 2d"), Some(IpcCommand::Overview2d)));
    }
}
