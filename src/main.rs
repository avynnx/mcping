mod bedrock;
mod icon;
mod protocol;
mod status;
mod uninstall;

use std::io::IsTerminal;
use std::net::{IpAddr, SocketAddr};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use clap::Parser;
use hickory_resolver::TokioResolver;
use hickory_resolver::proto::rr::RData;
use owo_colors::{OwoColorize, Style};
use serde_json::{Value, json};

use status::Status;

const DEFAULT_PORT: u16 = 25565;
const BEDROCK_PORT: u16 = 19132;

#[derive(Parser)]
#[command(
    version,
    about = "Ping Minecraft Java and Bedrock servers from your terminal"
)]
struct Args {
    #[arg(
        required_unless_present = "uninstall",
        value_name = "SERVER",
        help = "host, host:port, IP or [ipv6]:port"
    )]
    servers: Vec<String>,

    #[arg(
        short,
        long,
        default_value_t = 5,
        value_name = "SECS",
        value_parser = clap::value_parser!(u64).range(1..=600),
        help = "Per-server timeout"
    )]
    timeout: u64,

    #[arg(short, long, help = "Ping Bedrock servers instead of Java")]
    bedrock: bool,

    #[arg(
        short,
        long,
        conflicts_with = "bedrock",
        help = "Ping both Java and Bedrock"
    )]
    all: bool,

    #[arg(short, long, help = "Print JSON instead")]
    json: bool,

    #[arg(short, long, help = "Don't draw the server icon")]
    no_icon: bool,

    #[arg(
        short = 's',
        long,
        default_value_t = 16,
        value_name = "PX",
        value_parser = clap::value_parser!(u16).range(2..=64),
        help = "Icon size in pixels"
    )]
    icon_size: u16,

    #[arg(short, long, help = "Show each step of the ping")]
    verbose: bool,

    #[arg(short, long, help = "Uninstall mcping")]
    uninstall: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Edition {
    Java,
    Bedrock,
}

impl Edition {
    fn name(self) -> &'static str {
        match self {
            Edition::Java => "Java",
            Edition::Bedrock => "Bedrock",
        }
    }
}

enum Details {
    Java(Status),
    Bedrock(bedrock::Status),
}

struct Reply {
    target: String,
    redirected: bool,
    details: Details,
    raw: Value,
    latency: Duration,
}

struct Outcome {
    server: String,
    edition: Edition,
    log: Vec<String>,
    result: Result<Reply>,
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
    if args.uninstall {
        return match uninstall::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e:#}");
                ExitCode::FAILURE
            }
        };
    }

    let timeout = Duration::from_secs(args.timeout);
    let forced = std::env::var_os("CLICOLOR_FORCE").is_some_and(|v| v != "0");
    let color =
        (forced || std::io::stdout().is_terminal()) && std::env::var_os("NO_COLOR").is_none();
    let icon_size = (color && !args.no_icon).then_some(usize::from(args.icon_size));
    let (bedrock, all) = (args.bedrock, args.all);

    let tasks: Vec<_> = args
        .servers
        .into_iter()
        .flat_map(|server| {
            editions(&server, bedrock, all)
                .into_iter()
                .map(move |edition| {
                    let server = server.clone();
                    tokio::spawn(async move {
                        let mut log = Vec::new();
                        let result = match tokio::time::timeout(
                            timeout,
                            query(&server, edition, all, &mut log),
                        )
                        .await
                        {
                            Ok(result) => result,
                            Err(_) => Err(anyhow!(timed_out(&log))),
                        };
                        Outcome {
                            server,
                            edition,
                            log,
                            result,
                        }
                    })
                })
        })
        .collect();

    let mut outcomes = Vec::new();
    for task in tasks {
        match task.await {
            Ok(outcome) => outcomes.push(outcome),
            Err(e) => eprintln!("{e}"),
        }
    }

    let failed = outcomes.iter().any(|outcome| {
        outcome.result.is_err()
            && !outcomes
                .iter()
                .any(|other| other.server == outcome.server && other.result.is_ok())
    });
    if args.json {
        if args.verbose {
            for outcome in &outcomes {
                for step in &outcome.log {
                    eprintln!("{}: {step}", label(outcome, all));
                }
            }
        }
        print_json(&outcomes);
    } else {
        for outcome in &outcomes {
            if args.verbose {
                print_log(&outcome.log, color);
            }
            let name = label(outcome, all);
            match &outcome.result {
                Ok(reply) => print_reply(&name, reply, color, icon_size),
                Err(e) => print_error(&name, e, color),
            }
        }
    }

    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn editions(server: &str, bedrock: bool, all: bool) -> Vec<Edition> {
    if all {
        vec![Edition::Java, Edition::Bedrock]
    } else if bedrock || matches!(split_address(server), Ok((_, Some(p))) if is_bedrock_port(p)) {
        vec![Edition::Bedrock]
    } else {
        vec![Edition::Java]
    }
}

fn label(outcome: &Outcome, all: bool) -> String {
    if all {
        format!("{} ({})", outcome.server, outcome.edition.name())
    } else {
        outcome.server.clone()
    }
}

async fn query(server: &str, edition: Edition, all: bool, log: &mut Vec<String>) -> Result<Reply> {
    match edition {
        Edition::Java => query_java(server, all, log).await,
        Edition::Bedrock => query_bedrock(server, all, log).await,
    }
}

fn is_bedrock_port(port: u16) -> bool {
    matches!(port, 19132 | 19133)
}

/// With -a, a typed port belongs to the edition it looks like: 19132/19133 to Bedrock, anything
/// else to Java. The other edition falls back to its own default.
fn port_for(edition: Edition, port: Option<u16>, all: bool) -> Option<u16> {
    let port = port?;
    if !all || is_bedrock_port(port) == (edition == Edition::Bedrock) {
        Some(port)
    } else {
        None
    }
}

fn host_port(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

async fn resolve(target: &str, port: u16, log: &mut Vec<String>) -> Result<Vec<SocketAddr>> {
    let started = Instant::now();
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((target, port))
        .await
        .with_context(|| format!("couldn't resolve {target}"))?
        .collect();
    if target.parse::<IpAddr>().is_err() {
        let ips: Vec<String> = addrs.iter().map(|addr| addr.ip().to_string()).collect();
        log.push(format!(
            "resolved {target} -> {} ({} ms)",
            protocol::short_list(&ips),
            started.elapsed().as_millis()
        ));
    }
    Ok(addrs)
}

async fn query_bedrock(server: &str, all: bool, log: &mut Vec<String>) -> Result<Reply> {
    let (host, port) = split_address(server)?;
    let port = port_for(Edition::Bedrock, port, all).unwrap_or(BEDROCK_PORT);
    let addrs = resolve(host, port, log).await?;
    let pong = bedrock::ping(&addrs, log).await?;
    Ok(Reply {
        target: host_port(host, port),
        redirected: false,
        raw: serde_json::to_value(&pong.status)?,
        details: Details::Bedrock(pong.status),
        latency: pong.latency,
    })
}

async fn query_java(server: &str, all: bool, log: &mut Vec<String>) -> Result<Reply> {
    let (host, port) = split_address(server)?;
    let port = port_for(Edition::Java, port, all);
    let (target, target_port) = match port {
        Some(port) => (host.to_string(), port),
        None if host.parse::<IpAddr>().is_ok() || host == "localhost" => {
            (host.to_string(), DEFAULT_PORT)
        }
        None => {
            let started = Instant::now();
            match resolve_srv(host).await {
                Some((target, port)) => {
                    log.push(format!(
                        "SRV _minecraft._tcp.{host} -> {target}:{port} ({} ms)",
                        started.elapsed().as_millis()
                    ));
                    (target, port)
                }
                None => {
                    log.push(format!(
                        "no SRV record for {host}, using port {DEFAULT_PORT}"
                    ));
                    (host.to_string(), DEFAULT_PORT)
                }
            }
        }
    };

    let addrs = resolve(&target, target_port, log).await?;
    let pong = protocol::ping(&addrs, host, target_port, log).await?;
    let mut raw: Value = serde_json::from_str(&pong.json).context("server sent invalid JSON")?;
    if let Some(players) = raw.get_mut("players").and_then(Value::as_object_mut) {
        players.remove("sample");
    }
    let status = serde_json::from_value(raw.clone()).context("server sent an unexpected status")?;

    let redirected =
        !(target.eq_ignore_ascii_case(host) && (port.is_some() || target_port == DEFAULT_PORT));
    Ok(Reply {
        target: host_port(&target, target_port),
        redirected,
        details: Details::Java(status),
        raw,
        latency: pong.latency,
    })
}

fn split_address(server: &str) -> Result<(&str, Option<u16>)> {
    let (host, port) = if let Some(rest) = server.strip_prefix('[') {
        let (host, rest) = rest.split_once(']').context("missing ']' in address")?;
        match rest {
            "" => (host, None),
            _ => match rest.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None => bail!("unexpected {rest:?} after ']'"),
            },
        }
    } else {
        match server.rsplit_once(':') {
            Some((host, port)) if !host.contains(':') => (host, Some(port)),
            Some(_) if server.parse::<std::net::Ipv6Addr>().is_err() => {
                bail!("put IPv6 addresses in brackets, like [::1]:25565")
            }
            _ => (server, None),
        }
    };
    if host.trim().is_empty() {
        bail!("missing host");
    }
    let port = match port {
        Some(port) => match port.parse::<u16>() {
            Ok(p) if p != 0 => Some(p),
            _ => bail!("invalid port {port}"),
        },
        None => None,
    };
    Ok((host, port))
}

fn timed_out(log: &[String]) -> &'static str {
    match log.last() {
        Some(step) if step.starts_with("connecting") => "timed out while connecting",
        Some(step) if step.starts_with("sent") => "timed out waiting for the server to respond",
        _ => "timed out",
    }
}

fn describe(error: &anyhow::Error) -> String {
    use std::io::ErrorKind;
    match error
        .downcast_ref::<std::io::Error>()
        .map(std::io::Error::kind)
    {
        Some(ErrorKind::ConnectionRefused) => {
            "connection refused, nothing is listening on that port".to_string()
        }
        Some(
            ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::UnexpectedEof,
        ) => "server closed the connection".to_string(),
        _ => format!("{error:#}"),
    }
}

async fn resolve_srv(host: &str) -> Option<(String, u16)> {
    let resolver = TokioResolver::builder_tokio().ok()?.build().ok()?;
    let lookup = resolver
        .srv_lookup(format!("_minecraft._tcp.{host}."))
        .await
        .ok()?;
    lookup
        .answers()
        .iter()
        .filter_map(|record| match &record.data {
            RData::SRV(srv) => Some(srv),
            _ => None,
        })
        .map(|srv| {
            let target = srv.target.to_utf8();
            let target = target.trim_end_matches('.').to_string();
            (
                srv.priority,
                std::cmp::Reverse(srv.weight),
                target,
                srv.port,
            )
        })
        .filter(|(_, _, target, _)| !target.is_empty())
        .min()
        .map(|(_, _, target, port)| (target, port))
}

fn styled(text: &str, style: &status::Style) -> String {
    let mut out = Style::new();
    if let Some((r, g, b)) = style.color {
        out = out.truecolor(r, g, b);
    }
    if style.bold {
        out = out.bold();
    }
    if style.italic {
        out = out.italic();
    }
    text.style(out).to_string()
}

fn motd_lines(spans: &[status::Span], color: bool) -> Vec<String> {
    let mut lines: Vec<Vec<(&str, &status::Style)>> = vec![Vec::new()];
    for span in spans {
        for (i, part) in span.text.split('\n').enumerate() {
            if i > 0 {
                lines.push(Vec::new());
            }
            if let Some(line) = lines.last_mut() {
                line.push((part, &span.style));
            }
        }
    }

    lines
        .into_iter()
        .filter_map(|mut parts| {
            while parts
                .first()
                .is_some_and(|(text, _)| text.trim().is_empty())
            {
                parts.remove(0);
            }
            while parts.last().is_some_and(|(text, _)| text.trim().is_empty()) {
                parts.pop();
            }
            let last = parts.len().checked_sub(1)?;
            let mut line = String::new();
            for (i, (text, style)) in parts.into_iter().enumerate() {
                let text = if i == 0 { text.trim_start() } else { text };
                let text = if i == last { text.trim_end() } else { text };
                if color {
                    line.push_str(&styled(text, style));
                } else {
                    line.push_str(text);
                }
            }
            Some(line)
        })
        .collect()
}

fn thousands(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

fn info(details: &Details) -> String {
    match details {
        Details::Java(status) => {
            let mut parts = Vec::new();
            if let Some(players) = &status.players {
                parts.push(format!(
                    "{}/{} players",
                    thousands(players.online),
                    thousands(players.max)
                ));
            }
            if let Some(version) = &status.version {
                let name = status::plain(&status::spans(&Value::String(version.name.clone())));
                parts.push(format!("{} (protocol {})", name.trim(), version.protocol));
            }
            parts.join(" · ")
        }
        Details::Bedrock(status) => {
            let protocol = status.version.protocol;
            let version = match status::plain(&status::bedrock_spans(&status.version.name)).trim() {
                "" => format!("Bedrock (protocol {protocol})"),
                name => format!("Bedrock {name} (protocol {protocol})"),
            };
            let mut parts = vec![
                format!(
                    "{}/{} players",
                    thousands(status.players.online),
                    thousands(status.players.max)
                ),
                version,
            ];
            if !status.game_mode.is_empty() {
                parts.push(status.game_mode.clone());
            }
            if status.education {
                parts.push("Education".to_string());
            }
            parts.join(" · ")
        }
    }
}

fn print_reply(name: &str, reply: &Reply, color: bool, icon_size: Option<usize>) {
    let ms = reply.latency.as_millis();
    let latency = format!("{ms} ms");
    let target = if reply.redirected {
        format!(" → {}", reply.target)
    } else {
        String::new()
    };

    let mut lines = Vec::new();
    if color {
        let latency_style = match ms {
            0..80 => Style::new().green(),
            80..200 => Style::new().yellow(),
            _ => Style::new().red(),
        };
        lines.push(format!(
            "{} {}{}  {}",
            "●".green(),
            name.bold(),
            target.dimmed(),
            latency.style(latency_style)
        ));
    } else {
        lines.push(format!("● {name}{target}  {latency}"));
    }

    let motd = match &reply.details {
        Details::Java(status) => status::spans(&status.description),
        Details::Bedrock(status) => {
            status::bedrock_spans(&format!("{}\n{}", status.motd, status.level_name))
        }
    };
    for line in motd_lines(&motd, color) {
        lines.push(format!("  {line}"));
    }

    let info = info(&reply.details);
    if !info.is_empty() {
        lines.push(if color {
            format!("  {}", info.dimmed())
        } else {
            format!("  {info}")
        });
    }

    let icon = icon_size.and_then(|size| {
        let image = match &reply.details {
            Details::Java(status) => icon::decode(status.favicon.as_deref()?)?,
            Details::Bedrock(_) => icon::bedrock(),
        };
        Some((image.render(size), size))
    });
    match icon {
        Some((icon, width)) => {
            for i in 0..icon.len().max(lines.len()) {
                let left = icon.get(i).map_or_else(|| " ".repeat(width), Clone::clone);
                println!("{left}  {}", lines.get(i).map_or("", String::as_str));
            }
        }
        None => {
            for line in lines {
                println!("{line}");
            }
        }
    }
    println!();
}

fn print_log(log: &[String], color: bool) {
    for step in log {
        if color {
            println!("{}", format!("→ {step}").dimmed());
        } else {
            println!("→ {step}");
        }
    }
}

fn print_error(server: &str, error: &anyhow::Error, color: bool) {
    let message = describe(error);
    if color {
        println!("{} {}  {}\n", "✗".red(), server.bold(), message.red());
    } else {
        println!("✗ {server}  {message}\n");
    }
}

fn print_json(outcomes: &[Outcome]) {
    let out: Vec<Value> = outcomes
        .iter()
        .map(|outcome| {
            let edition = outcome.edition.name().to_lowercase();
            match &outcome.result {
                Ok(reply) => json!({
                    "server": outcome.server,
                    "edition": edition,
                    "online": true,
                    "address": reply.target,
                    "latency_ms": reply.latency.as_millis() as u64,
                    "status": reply.raw,
                }),
                Err(e) => json!({
                    "server": outcome.server,
                    "edition": edition,
                    "online": false,
                    "error": describe(e),
                }),
            }
        })
        .collect();
    println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
}

#[cfg(test)]
mod tests {
    use super::{
        Args, Edition, editions, host_port, motd_lines, port_for, split_address, status, thousands,
        timed_out,
    };
    use serde_json::json;

    #[test]
    fn cli_is_valid() {
        use clap::CommandFactory;
        Args::command().debug_assert();
    }

    /// The installers ship the scripts in `completions/`. After changing the options, run
    /// `UPDATE_COMPLETIONS=1 cargo test` to regenerate them.
    #[test]
    fn completion_scripts_are_up_to_date() {
        use clap::CommandFactory;
        use clap_complete::Shell;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("completions");
        let update = std::env::var_os("UPDATE_COMPLETIONS").is_some();
        for (shell, file) in [
            (Shell::Bash, "mcping.bash"),
            (Shell::Zsh, "_mcping"),
            (Shell::Fish, "mcping.fish"),
            (Shell::PowerShell, "mcping.ps1"),
        ] {
            let mut script = Vec::new();
            clap_complete::generate(shell, &mut Args::command(), "mcping", &mut script);
            let path = dir.join(file);
            if update {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(&path, &script).unwrap();
            }
            let saved = std::fs::read(&path).unwrap_or_default();
            assert!(
                saved == script,
                "completions/{file} is out of date, run: UPDATE_COMPLETIONS=1 cargo test"
            );
        }
    }

    #[test]
    fn picks_editions() {
        assert_eq!(editions("mc.hypixel.net", false, false), [Edition::Java]);
        assert_eq!(
            editions("geo.hivebedrock.network", true, false),
            [Edition::Bedrock]
        );
        assert_eq!(
            editions("mco.cubecraft.net:19132", false, false),
            [Edition::Bedrock]
        );
        assert_eq!(editions("[::1]:19133", false, false), [Edition::Bedrock]);
        assert_eq!(editions("1.2.3.4:25565", false, false), [Edition::Java]);
        assert_eq!(
            editions("play.example.net", false, true),
            [Edition::Java, Edition::Bedrock]
        );
    }

    #[test]
    fn motd_drops_centering_whitespace() {
        let spans = status::spans(&json!("        §aHypixel §c[1.8]  \n   \n     §eSKYBLOCK"));
        assert_eq!(motd_lines(&spans, false), ["Hypixel [1.8]", "SKYBLOCK"]);
    }

    #[test]
    fn formats_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(25679), "25,679");
        assert_eq!(thousands(200000), "200,000");
        assert_eq!(thousands(-1234567), "-1,234,567");
    }

    #[test]
    fn splits_addresses() {
        assert_eq!(
            split_address("play.example.net").unwrap(),
            ("play.example.net", None)
        );
        assert_eq!(
            split_address("1.2.3.4:25570").unwrap(),
            ("1.2.3.4", Some(25570))
        );
        assert_eq!(split_address("[::1]:25565").unwrap(), ("::1", Some(25565)));
        assert_eq!(split_address("::1").unwrap(), ("::1", None));
        assert!(split_address("host:notaport").is_err());
    }

    #[test]
    fn rejects_bad_addresses() {
        let error = |server| split_address(server).unwrap_err().to_string();
        assert_eq!(error(""), "missing host");
        assert_eq!(error(":25565"), "missing host");
        assert_eq!(error("[]:25565"), "missing host");
        assert_eq!(error("host:0"), "invalid port 0");
        assert_eq!(error("host:99999"), "invalid port 99999");
        assert_eq!(error("host:abc"), "invalid port abc");
        assert_eq!(error("[::1]:0"), "invalid port 0");
        assert_eq!(error("[::1]junk"), "unexpected \"junk\" after ']'");
        assert_eq!(
            error("2001:db8::1:25565"),
            "put IPv6 addresses in brackets, like [::1]:25565"
        );
    }

    #[test]
    fn brackets_ipv6_in_output() {
        assert_eq!(host_port("::1", 25565), "[::1]:25565");
        assert_eq!(host_port("1.2.3.4", 25565), "1.2.3.4:25565");
        assert_eq!(host_port("mc.hypixel.net", 25565), "mc.hypixel.net:25565");
    }

    #[test]
    fn all_gives_a_typed_port_to_the_matching_edition() {
        assert_eq!(port_for(Edition::Java, Some(25570), true), Some(25570));
        assert_eq!(port_for(Edition::Bedrock, Some(25570), true), None);
        assert_eq!(port_for(Edition::Java, Some(19132), true), None);
        assert_eq!(port_for(Edition::Bedrock, Some(19132), true), Some(19132));
        assert_eq!(port_for(Edition::Bedrock, Some(25570), false), Some(25570));
        assert_eq!(port_for(Edition::Java, None, true), None);
    }

    #[test]
    fn says_where_it_timed_out() {
        let log = |steps: &[&str]| steps.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(timed_out(&log(&[])), "timed out");
        assert_eq!(
            timed_out(&log(&[
                "resolved a -> 1.2.3.4",
                "connecting to 1.2.3.4:25565"
            ])),
            "timed out while connecting"
        );
        assert_eq!(
            timed_out(&log(&[
                "connected to 1.2.3.4:25565",
                "sent ping (10 bytes)"
            ])),
            "timed out waiting for the server to respond"
        );
    }
}
