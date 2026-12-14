//! Command line and environment configuration.
use std::net::SocketAddr;
use std::path::PathBuf;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_BIND: &str = "0.0.0.0:8787";
pub const DEFAULT_DATA: &str = "/media/developer/tvcontrol-kick-data.json";
pub const FALLBACK_IP: &str = "10.1.1.252";

pub const USAGE: &str = "kick-daemon - Kick TV backend for webOS

USAGE: kick-daemon [--bind IP:PORT | --port PORT] [--data PATH]

  --bind IP:PORT   listen address (env KICK_DAEMON_BIND, default 0.0.0.0:8787)
  --port PORT      shorthand for --bind 0.0.0.0:PORT
  --data PATH      JSON data file (env KICK_DAEMON_DATA,
                   default /media/developer/tvcontrol-kick-data.json)
  -V, --version    print version
  -h, --help       print this help";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub bind: SocketAddr,
    pub data: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Cli {
    Run(Config),
    Help,
    Version,
}

fn parse_bind(s: &str) -> Result<SocketAddr, String> {
    s.trim()
        .parse::<SocketAddr>()
        .map_err(|_| format!("invalid bind address '{s}' (expected IP:PORT, e.g. 0.0.0.0:8787)"))
}

/// Parse arguments (without argv[0]). CLI flags win over environment, which wins over defaults.
pub fn parse<I, F>(args: I, env: F) -> Result<Cli, String>
where
    I: IntoIterator<Item = String>,
    F: Fn(&str) -> Option<String>,
{
    let mut bind: Option<SocketAddr> = None;
    let mut data: Option<PathBuf> = None;
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        let (key, inline) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let mut value = |name: &str| -> Result<String, String> {
            match inline.clone() {
                Some(v) => Ok(v),
                None => it.next().ok_or_else(|| format!("{name} needs a value")),
            }
        };
        match key.as_str() {
            "-h" | "--help" => return Ok(Cli::Help),
            "-V" | "--version" => return Ok(Cli::Version),
            "--bind" => bind = Some(parse_bind(&value("--bind")?)?),
            "--port" => {
                let v = value("--port")?;
                let p: u16 = v.trim().parse().map_err(|_| format!("invalid --port '{v}'"))?;
                bind = Some(SocketAddr::from(([0, 0, 0, 0], p)));
            }
            "--data" => {
                let v = value("--data")?;
                if v.trim().is_empty() {
                    return Err("--data must not be empty".into());
                }
                data = Some(PathBuf::from(v));
            }
            other => return Err(format!("unknown argument '{other}'")),
        }
    }
    let bind = match bind {
        Some(b) => b,
        None => match env("KICK_DAEMON_BIND").filter(|s| !s.trim().is_empty()) {
            Some(s) => parse_bind(&s)?,
            None => DEFAULT_BIND.parse().expect("default bind"),
        },
    };
    let data = data
        .or_else(|| env("KICK_DAEMON_DATA").filter(|s| !s.trim().is_empty()).map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DATA));
    Ok(Cli::Run(Config { bind, data }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }
    fn no_env(_: &str) -> Option<String> {
        None
    }
    fn run(c: Result<Cli, String>) -> Config {
        match c.unwrap() {
            Cli::Run(c) => c,
            other => panic!("expected Run, got {other:?}"),
        }
    }

    #[test]
    fn defaults_match_live_service() {
        let c = run(parse(args(&[]), no_env));
        assert_eq!(c.bind.to_string(), "0.0.0.0:8787");
        assert_eq!(c.data, PathBuf::from("/media/developer/tvcontrol-kick-data.json"));
    }

    #[test]
    fn env_overrides_defaults_and_cli_overrides_env() {
        let env = |k: &str| match k {
            "KICK_DAEMON_BIND" => Some("127.0.0.1:18787".to_string()),
            "KICK_DAEMON_DATA" => Some("/tmp/kick-daemon-test-data.json".to_string()),
            _ => None,
        };
        let c = run(parse(args(&[]), env));
        assert_eq!(c.bind.to_string(), "127.0.0.1:18787");
        assert_eq!(c.data, PathBuf::from("/tmp/kick-daemon-test-data.json"));
        let c = run(parse(args(&["--bind=0.0.0.0:9000", "--data", "/tmp/x.json"]), env));
        assert_eq!(c.bind.to_string(), "0.0.0.0:9000");
        assert_eq!(c.data, PathBuf::from("/tmp/x.json"));
    }

    #[test]
    fn port_shorthand_and_errors() {
        assert_eq!(run(parse(args(&["--port", "18787"]), no_env)).bind.to_string(), "0.0.0.0:18787");
        assert!(parse(args(&["--bind", "nope"]), no_env).is_err());
        assert!(parse(args(&["--port"]), no_env).is_err());
        assert!(parse(args(&["--wat"]), no_env).is_err());
        assert_eq!(parse(args(&["--help"]), no_env).unwrap(), Cli::Help);
        assert_eq!(parse(args(&["-V"]), no_env).unwrap(), Cli::Version);
    }
}
