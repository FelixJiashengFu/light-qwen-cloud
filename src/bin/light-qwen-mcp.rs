use light_qwen_cloud::mcp::{McpServer, serve};
use std::{
    env,
    io::{self, BufReader},
    path::PathBuf,
};

/// Hosts that do not expand `${PLUGIN_DATA}` pass it on literally. Using it
/// would keep transcripts in an oddly named folder below the working directory.
fn usable(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    let path = PathBuf::from(value);
    (!value.contains("${") && path.is_absolute()).then_some(path)
}

fn resolve_data_dir(
    args: impl IntoIterator<Item = String>,
    var: impl Fn(&str) -> Option<String>,
) -> Option<PathBuf> {
    args.into_iter()
        .filter_map(|arg| arg.strip_prefix("--data-dir=").and_then(usable))
        .next()
        .or_else(|| {
            ["LIGHT_QWEN_DATA_DIR", "PLUGIN_DATA"]
                .into_iter()
                .find_map(|name| usable(&var(name)?))
        })
}

fn main() -> io::Result<()> {
    let args = env::args_os()
        .skip(1)
        .filter_map(|arg| arg.into_string().ok());
    let data_dir = resolve_data_dir(args, |name| env::var(name).ok());
    let keychain_account = Some("Antigravity Token Plan".to_owned());
    let server = McpServer::open(data_dir, keychain_account);
    serve(server, BufReader::new(io::stdin()), io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_skips_unexpanded_and_relative_values() {
        let (good, other) = if cfg!(windows) {
            (r"C:\plugin data", "D:/other")
        } else {
            ("/plugin data", "/other")
        };
        let resolve = |args: &[&str], vars: &[(&str, &str)]| {
            resolve_data_dir(args.iter().map(|s| (*s).to_owned()), |name| {
                vars.iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            })
        };
        let flag = format!("--data-dir= {good} ");
        assert_eq!(resolve(&[&flag], &[]), Some(good.into()));
        for bad in ["", "data", "./data", "${PLUGIN_DATA}"] {
            let bad_flag = format!("--data-dir={bad}");
            assert_eq!(resolve(&[&bad_flag], &[]), None);
            assert_eq!(resolve(&[&bad_flag, &flag], &[]), Some(good.into()));
            assert_eq!(
                resolve(
                    &[&bad_flag],
                    &[("LIGHT_QWEN_DATA_DIR", bad), ("PLUGIN_DATA", other)]
                ),
                Some(other.into())
            );
        }
        let literal = format!("--data-dir={good}/${{PLUGIN_DATA}}");
        assert_eq!(resolve(&[&literal], &[]), None);
    }
}
