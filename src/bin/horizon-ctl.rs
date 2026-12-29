use std::{
    env,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    process::ExitCode,
};

fn socket_path() -> PathBuf {
    if let Some(dir) = env::var_os("HORIZON_IPC_SOCK") {
        PathBuf::from(dir)
    } else if let Some(dir) = env::var_os("XDG_RUNTIME_DIR") {
        PathBuf::from(dir).join("horizon-ipc.sock")
    } else {
        PathBuf::from("/tmp/horizon-ipc.sock")
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help") {
        eprintln!(
            "Usage: horizon-ctl <command>\n\
             Commands:\n  \
               launcher [toggle|open|close]\n  \
               wallpapers | spawn-wallpapers [toggle|open|close]\n  \
               mode [tiling|canvas|toggle]\n  \
               change-mode-tiling | change-mode-canvas | change-mode-toggle\n  \
               overview | spawn-overview [toggle|open|close|3d|2d]\n  \
               reload-config\n  \
               spawn <cmd>\n  \
               ping"
        );
        return if args.is_empty() {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        };
    }

    let path = socket_path();
    let mut stream = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("horizon-ctl: failed to connect to {}: {err}", path.display());
            return ExitCode::FAILURE;
        }
    };

    let cmd = args.join(" ");
    if let Err(err) = writeln!(stream, "{cmd}") {
        eprintln!("horizon-ctl: write error: {err}");
        return ExitCode::FAILURE;
    }

    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    if let Err(err) = reader.read_line(&mut resp) {
        eprintln!("horizon-ctl: read error: {err}");
        return ExitCode::FAILURE;
    }

    let resp = resp.trim();
    println!("{resp}");
    if resp.starts_with("error:") {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
