use light_qwen_cloud::mcp::McpServer;
use serde_json::{Value, json};
use std::{
    env,
    io::{self, BufRead, Write},
    path::PathBuf,
};
use zeroize::Zeroize;

fn resolve_data_dir() -> Option<PathBuf> {
    for arg in env::args().skip(1) {
        if let Some(val) = arg.strip_prefix("--data-dir=") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed));
            }
        }
    }
    for var in ["LIGHT_QWEN_DATA_DIR", "PLUGIN_DATA"] {
        if let Ok(val) = env::var(var)
            && !val.trim().is_empty()
        {
            return Some(PathBuf::from(val.trim()));
        }
    }
    None
}

fn main() -> io::Result<()> {
    let data_dir = resolve_data_dir();
    let keychain_account = Some("Antigravity Token Plan".to_owned());
    let mut server = McpServer::open(data_dir, keychain_account);

    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    let mut line = String::new();
    loop {
        line.clear();
        if stdin.read_line(&mut line)? == 0 {
            break;
        }
        if line.len() > 2 * 1024 * 1024 {
            let err = json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Request exceeds 2 MiB limit"}});
            writeln!(stdout, "{err}")?;
            stdout.flush()?;
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: Result<Value, _> = serde_json::from_str(trimmed);
        line.zeroize();
        let msg = match parsed {
            Ok(v) => v,
            Err(_) => {
                let err = json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}});
                writeln!(stdout, "{err}")?;
                stdout.flush()?;
                continue;
            }
        };
        if let Some(reply) = server.handle_message(&msg) {
            writeln!(stdout, "{reply}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
