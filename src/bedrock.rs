use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow, bail};
use serde::Serialize;
use tokio::net::UdpSocket;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::protocol::short_list;
use crate::status::{Players, Version};

const MAGIC: [u8; 16] = [
    0x00, 0xff, 0xff, 0x00, 0xfe, 0xfe, 0xfe, 0xfe, 0xfd, 0xfd, 0xfd, 0xfd, 0x12, 0x34, 0x56, 0x78,
];
const UNCONNECTED_PING: u8 = 0x01;
const UNCONNECTED_PONG: u8 = 0x1c;
const RESEND: Duration = Duration::from_secs(1);
const NOT_BEDROCK: &str = "doesn't look like a Bedrock server";

#[derive(Serialize)]
pub struct Status {
    pub motd: String,
    pub level_name: String,
    pub version: Version,
    pub players: Players,
    pub game_mode: String,
    pub education: bool,
}

pub struct Pong {
    pub status: Status,
    pub latency: Duration,
}

struct Answer {
    addr: SocketAddr,
    bytes: usize,
    text: String,
    latency: Duration,
    tries: usize,
}

fn ping_packet(time: i64, guid: i64) -> Vec<u8> {
    let mut out = Vec::with_capacity(33);
    out.push(UNCONNECTED_PING);
    out.extend_from_slice(&time.to_be_bytes());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&guid.to_be_bytes());
    out
}

fn parse_pong(packet: &[u8]) -> Result<(i64, String)> {
    if packet.len() < 35 || packet[0] != UNCONNECTED_PONG || packet[17..33] != MAGIC {
        bail!(NOT_BEDROCK);
    }
    let time = i64::from_be_bytes(packet[1..9].try_into()?);
    let len = usize::from(u16::from_be_bytes([packet[33], packet[34]]));
    let text = packet
        .get(35..35 + len)
        .ok_or_else(|| anyhow!(NOT_BEDROCK))?;
    Ok((time, String::from_utf8_lossy(text).into_owned()))
}

fn parse_status(text: &str) -> Result<Status> {
    let fields: Vec<&str> = text.split(';').collect();
    if fields.len() < 6 || !matches!(fields[0], "MCPE" | "MCEE") {
        bail!(NOT_BEDROCK);
    }
    let field = |i: usize| fields.get(i).map_or("", |f| f).to_string();
    let number = |i: usize| {
        fields
            .get(i)
            .and_then(|f| f.trim().parse::<i64>().ok())
            .unwrap_or(0)
    };
    Ok(Status {
        motd: field(1),
        level_name: field(7),
        version: Version {
            name: field(3),
            protocol: i32::try_from(number(2)).unwrap_or(0),
        },
        players: Players {
            online: number(4),
            max: number(5),
        },
        game_mode: field(8),
        education: fields[0] == "MCEE",
    })
}

fn refused(error: io::Error) -> io::Error {
    match error.kind() {
        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionRefused => {
            io::ErrorKind::ConnectionRefused.into()
        }
        _ => error,
    }
}

async fn ask(addr: SocketAddr, guid: i64) -> Result<Answer> {
    let local: SocketAddr = if addr.is_ipv4() {
        (Ipv4Addr::UNSPECIFIED, 0).into()
    } else {
        (Ipv6Addr::UNSPECIFIED, 0).into()
    };
    let socket = UdpSocket::bind(local).await?;
    socket.connect(addr).await?;

    let mut sent: Vec<Instant> = Vec::new();
    let mut buf = [0; 2048];
    loop {
        let index = sent.len() as i64;
        sent.push(Instant::now());
        socket
            .send(&ping_packet(index, guid))
            .await
            .map_err(refused)?;
        let deadline = Instant::now() + RESEND;
        if let Ok(received) = tokio::time::timeout_at(deadline, socket.recv(&mut buf)).await {
            let bytes = received.map_err(refused)?;
            let (time, text) = parse_pong(&buf[..bytes])?;
            let started = usize::try_from(time)
                .ok()
                .and_then(|i| sent.get(i))
                .or(sent.last());
            return Ok(Answer {
                addr,
                bytes,
                text,
                latency: started.map_or(Duration::ZERO, |t| t.elapsed()),
                tries: sent.len(),
            });
        }
    }
}

pub async fn ping(addrs: &[SocketAddr], log: &mut Vec<String>) -> Result<Pong> {
    let list: Vec<String> = addrs.iter().map(SocketAddr::to_string).collect();
    let guid = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64);
    log.push(format!(
        "sent ping to {} ({} bytes, resending every second)",
        short_list(&list),
        ping_packet(0, guid).len()
    ));

    let mut pings = JoinSet::new();
    for &addr in addrs {
        pings.spawn(ask(addr, guid));
    }
    let mut last = None;
    while let Some(attempt) = pings.join_next().await {
        match attempt {
            Ok(Ok(answer)) => {
                let tries = match answer.tries {
                    1 => String::new(),
                    n => format!(", after {n} tries"),
                };
                log.push(format!(
                    "got pong from {} ({} bytes, {} ms{tries})",
                    answer.addr,
                    answer.bytes,
                    answer.latency.as_millis()
                ));
                return Ok(Pong {
                    status: parse_status(&answer.text)?,
                    latency: answer.latency,
                });
            }
            Ok(Err(e)) => last = Some(e),
            Err(_) => {}
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("no addresses to ping")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pong(time: i64, text: &str) -> Vec<u8> {
        let mut out = vec![UNCONNECTED_PONG];
        out.extend_from_slice(&time.to_be_bytes());
        out.extend_from_slice(&42i64.to_be_bytes());
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&(text.len() as u16).to_be_bytes());
        out.extend_from_slice(text.as_bytes());
        out
    }

    #[test]
    fn builds_unconnected_ping() {
        let packet = ping_packet(7, 9);
        assert_eq!(packet.len(), 33);
        assert_eq!(packet[0], 0x01);
        assert_eq!(packet[1..9], 7i64.to_be_bytes());
        assert_eq!(packet[9..25], MAGIC);
        assert_eq!(packet[25..33], 9i64.to_be_bytes());
    }

    #[test]
    fn reads_pong() {
        let (time, text) = parse_pong(&pong(3, "MCPE;hi")).unwrap();
        assert_eq!(time, 3);
        assert_eq!(text, "MCPE;hi");
    }

    #[test]
    fn rejects_bad_pongs() {
        assert!(parse_pong(&[]).is_err());
        assert!(parse_pong(&[0x1c; 40]).is_err());
        let mut short = pong(0, "MCPE;a;1;1.0;0;10");
        short.truncate(40);
        assert!(parse_pong(&short).is_err());
    }

    #[test]
    fn parses_full_status() {
        let status = parse_status(
            "MCPE;§aDedicated Server;766;1.21.50;3;10;13253860892328930865;Bedrock level;Survival;1;19132;19133;",
        )
        .unwrap();
        assert_eq!(status.motd, "§aDedicated Server");
        assert_eq!(status.level_name, "Bedrock level");
        assert_eq!(status.version.name, "1.21.50");
        assert_eq!(status.version.protocol, 766);
        assert_eq!(status.players.online, 3);
        assert_eq!(status.players.max, 10);
        assert_eq!(status.game_mode, "Survival");
        assert!(!status.education);
    }

    #[test]
    fn parses_short_status() {
        let status = parse_status("MCEE;Class;x;1.21;5;30").unwrap();
        assert_eq!(status.version.protocol, 0);
        assert_eq!(status.level_name, "");
        assert_eq!(status.game_mode, "");
        assert!(status.education);
    }

    #[test]
    fn rejects_non_bedrock_status() {
        assert!(parse_status("").is_err());
        assert!(parse_status("MCPE;too;short").is_err());
        assert!(parse_status("HTTP/1.1 400;a;b;c;d;e").is_err());
    }
}
