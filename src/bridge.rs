//! The one-shot bridge between the CLI and the Studio plugin.
//!
//! The plugin polls a fixed localhost port. Nothing listens there until a CLI
//! command starts: the command binds the port, hands its request to the
//! first matching Studio session that polls, waits for the result and exits.
//! There is no long-running server to crash, go stale or be pointed at the
//! wrong branch: every command reads the files fresh from the directory it
//! runs in.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Map, Value, json};
use tiny_http::{Header, Method, Request, Response, Server};

use crate::protocol::{PROTOCOL_VERSION, SessionInfo};

pub struct BridgeOptions {
    pub bind: String,
    pub port: u16,
    /// How long to wait for a Studio session to poll.
    pub connect_timeout: Duration,
    /// How long the plugin may take to run the command.
    pub result_timeout: Duration,
    /// How long to wait for the port when another wormhole command holds it.
    pub queue_timeout: Duration,
    /// How long to watch for other Studio sessions before picking the only one seen.
    pub discovery: Duration,
    /// Target a session by placeId, place name or session id prefix.
    pub place: Option<String>,
    /// From the project's `servePlaceIds`.
    pub serve_place_ids: Vec<u64>,
    /// Key under which the last used session is remembered (the project file).
    pub sticky_key: Option<String>,
    pub quiet: bool,
}

pub struct Outcome {
    pub session: SessionInfo,
    pub result: Value,
}

enum Incoming {
    Poll(Request, SessionInfo),
    Result(Request, Value),
}

/// Sends one command to Studio and returns the plugin's result.
///
/// `before_dispatch` sees the chosen session before the command is sent and
/// can refuse it. `on_result` runs when the result arrives, before the plugin
/// is answered; its return value is sent back to the plugin as the reply.
pub fn run(
    options: &BridgeOptions,
    kind: &str,
    payload: Map<String, Value>,
    before_dispatch: &mut dyn FnMut(&SessionInfo) -> Result<()>,
    on_result: &mut dyn FnMut(&SessionInfo, &Value) -> Value,
) -> Result<Outcome> {
    let mut connection = connect(options)?;
    before_dispatch(&connection.session)?;
    let result = connection.send(kind, payload, on_result)?;
    Ok(Outcome {
        session: connection.session.clone(),
        result,
    })
}

/// A Studio session that is waiting for commands. Several commands can be
/// sent in a row: the plugin polls again as soon as it reports a result.
pub struct Connection<'a> {
    options: &'a BridgeOptions,
    server: Server,
    pub session: SessionInfo,
    /// The session's latest poll, held until there is a command for it.
    waiting: Option<Request>,
}

impl Drop for Connection<'_> {
    fn drop(&mut self) {
        if let Some(request) = self.waiting.take() {
            respond_json(request, 200, r#"{"command":null}"#);
        }
    }
}

/// Binds the port and waits until a Studio session to talk to is chosen.
pub fn connect(options: &BridgeOptions) -> Result<Connection<'_>> {
    let server = bind(options)?;
    let started = Instant::now();
    let sticky = options.sticky_key.as_deref().and_then(load_sticky);
    let mut seen: Vec<SessionInfo> = Vec::new();
    let mut first_poll: Option<Instant> = None;
    let mut held: Vec<(Request, SessionInfo, Instant)> = Vec::new();
    let mut announced_wait = false;

    loop {
        if started.elapsed() > options.connect_timeout {
            release(&mut held);
            return Err(no_session_error(options, &seen));
        }
        if !announced_wait && !options.quiet && started.elapsed() > Duration::from_secs(2) {
            println!(
                "Waiting for Roblox Studio on {}:{} (is Studio open with the Wormhole plugin?)...",
                options.bind, options.port
            );
            announced_wait = true;
        }

        match server.recv_timeout(Duration::from_millis(25)) {
            Ok(Some(request)) => match accept(request) {
                Some(Incoming::Poll(request, session)) => {
                    if !seen.iter().any(|s| s.session_id == session.session_id) {
                        seen.push(session.clone());
                    }
                    first_poll.get_or_insert_with(Instant::now);
                    held.push((request, session, Instant::now()));
                }
                Some(Incoming::Result(request, _)) => {
                    respond_json(request, 409, r#"{"error":"unknown command id"}"#);
                }
                None => {}
            },
            Ok(None) => {}
            Err(error) => return Err(error).context("the local HTTP server failed"),
        }

        if let Some(index) = pick(options, sticky.as_deref(), &seen, &held, first_poll) {
            let (request, session, _) = held.remove(index);
            release(&mut held);
            if let Err(error) = check_protocol(&session) {
                respond_json(request, 200, r#"{"command":null}"#);
                return Err(error);
            }
            if !options.quiet && session.plugin_version != env!("CARGO_PKG_VERSION") {
                println!(
                    "note: the Studio plugin is v{} and this CLI is v{}; run `wormhole plugin install` and restart Studio to update it",
                    session.plugin_version,
                    env!("CARGO_PKG_VERSION")
                );
            }
            if let Some(key) = &options.sticky_key {
                save_sticky(key, &session.session_id);
            }
            return Ok(Connection {
                options,
                server,
                session,
                waiting: Some(request),
            });
        }
        if let Some(error) = ambiguity(options, &seen, first_poll) {
            release(&mut held);
            return Err(error);
        }

        // Don't hold other sessions' polls for long; they will poll again.
        let now = Instant::now();
        let mut index = 0;
        while index < held.len() {
            if now.duration_since(held[index].2) > Duration::from_secs(3) {
                let (request, _, _) = held.remove(index);
                respond_json(request, 200, r#"{"command":null}"#);
            } else {
                index += 1;
            }
        }
    }
}

impl Connection<'_> {
    /// Waits for the session's next poll; other sessions are told there's nothing to do.
    fn next_poll(&mut self) -> Result<Request> {
        if let Some(request) = self.waiting.take() {
            return Ok(request);
        }
        let started = Instant::now();
        loop {
            if started.elapsed() > self.options.connect_timeout {
                bail!(
                    "Studio {} stopped answering (was it closed, or the plugin reloaded?)",
                    self.session.describe()
                );
            }
            match self.server.recv_timeout(Duration::from_millis(25)) {
                Ok(Some(request)) => match accept(request) {
                    Some(Incoming::Poll(request, session)) => {
                        if session.session_id == self.session.session_id {
                            return Ok(request);
                        }
                        respond_json(request, 200, r#"{"command":null}"#);
                    }
                    Some(Incoming::Result(request, _)) => {
                        respond_json(request, 409, r#"{"error":"unknown command id"}"#);
                    }
                    None => {}
                },
                Ok(None) => {}
                Err(error) => return Err(error).context("the local HTTP server failed"),
            }
        }
    }

    /// Sends a command and waits for its result. `on_result` runs before the
    /// plugin is answered; its return value is sent back as the reply.
    pub fn send(
        &mut self,
        kind: &str,
        mut payload: Map<String, Value>,
        on_result: &mut dyn FnMut(&SessionInfo, &Value) -> Value,
    ) -> Result<Value> {
        let id = random_id();
        payload.insert("id".into(), Value::String(id.clone()));
        payload.insert("kind".into(), Value::String(kind.into()));
        let command_body = serde_json::to_string(&json!({ "command": Value::Object(payload) }))?;

        let request = self.next_poll()?;
        respond_json(request, 200, &command_body);
        let dispatched = Instant::now();

        loop {
            if dispatched.elapsed() > self.options.result_timeout {
                bail!(
                    "Studio {} took the command but did not report back within {}s \
                     (the plugin may have been reloaded or Studio is busy); try again or raise --timeout",
                    self.session.describe(),
                    self.options.result_timeout.as_secs()
                );
            }
            match self.server.recv_timeout(Duration::from_millis(25)) {
                Ok(Some(request)) => match accept(request) {
                    Some(Incoming::Poll(request, session)) => {
                        if session.session_id == self.session.session_id {
                            // It polled again before answering, so it lost the command
                            // (e.g. the plugin reloaded). Commands are idempotent: resend.
                            respond_json(request, 200, &command_body);
                        } else {
                            respond_json(request, 200, r#"{"command":null}"#);
                        }
                    }
                    Some(Incoming::Result(request, body)) => {
                        if body.get("id").and_then(Value::as_str) == Some(id.as_str()) {
                            let reply = on_result(&self.session, &body);
                            respond_json(request, 200, &reply.to_string());
                            return Ok(body);
                        }
                        respond_json(request, 409, r#"{"error":"unknown command id"}"#);
                    }
                    None => {}
                },
                Ok(None) => {}
                Err(error) => return Err(error).context("the local HTTP server failed"),
            }
        }
    }
}

/// Decides which held poll (if any) gets the command.
fn pick(
    options: &BridgeOptions,
    sticky: Option<&str>,
    seen: &[SessionInfo],
    held: &[(Request, SessionInfo, Instant)],
    first_poll: Option<Instant>,
) -> Option<usize> {
    if let Some(filter) = filter_matches(options) {
        return held.iter().position(|(_, session, _)| filter(session));
    }
    if let Some(sticky) = sticky
        && let Some(index) = held
            .iter()
            .position(|(_, session, _)| session.session_id == sticky)
    {
        return Some(index);
    }
    let discovered = first_poll.is_some_and(|t| t.elapsed() >= options.discovery);
    if discovered && seen.len() == 1 {
        return held
            .iter()
            .position(|(_, session, _)| session.session_id == seen[0].session_id);
    }
    None
}

fn ambiguity(
    options: &BridgeOptions,
    seen: &[SessionInfo],
    first_poll: Option<Instant>,
) -> Option<anyhow::Error> {
    if filter_matches(options).is_some() || seen.len() < 2 {
        return None;
    }
    if !first_poll.is_some_and(|t| t.elapsed() >= options.discovery) {
        return None;
    }
    let list: Vec<String> = seen
        .iter()
        .map(|s| format!("  - {}", s.describe()))
        .collect();
    Some(anyhow!(
        "{} Studio sessions are open:\n{}\nPick one with --place <placeId|place name|session id> \
         (or set servePlaceIds in the project file).",
        seen.len(),
        list.join("\n")
    ))
}

type SessionFilter<'a> = Box<dyn Fn(&SessionInfo) -> bool + 'a>;

fn filter_matches(options: &BridgeOptions) -> Option<SessionFilter<'_>> {
    if let Some(place) = &options.place {
        return Some(Box::new(move |session: &SessionInfo| {
            session.place_id.to_string() == *place
                || session.place_name.eq_ignore_ascii_case(place)
                || (place.len() >= 4 && session.session_id.starts_with(place.as_str()))
        }));
    }
    if !options.serve_place_ids.is_empty() {
        return Some(Box::new(move |session: &SessionInfo| {
            options.serve_place_ids.contains(&session.place_id)
        }));
    }
    None
}

fn check_protocol(session: &SessionInfo) -> Result<()> {
    if session.protocol == PROTOCOL_VERSION {
        return Ok(());
    }
    let reinstalled = crate::plugin::install(None).is_ok();
    bail!(
        "the Studio plugin speaks protocol {} but this CLI speaks protocol {}. {}Restart Studio so it loads the new plugin, then retry.",
        session.protocol,
        PROTOCOL_VERSION,
        if reinstalled {
            "The matching plugin has been installed. "
        } else {
            "Run `wormhole plugin install`. "
        }
    )
}

fn no_session_error(options: &BridgeOptions, seen: &[SessionInfo]) -> anyhow::Error {
    if !seen.is_empty() {
        let list: Vec<String> = seen
            .iter()
            .map(|s| format!("  - {}", s.describe()))
            .collect();
        let wanted = match &options.place {
            Some(place) => format!("--place {place}"),
            None => format!("servePlaceIds {:?}", options.serve_place_ids),
        };
        return anyhow!(
            "no open Studio session matches {wanted}. Sessions that answered:\n{}",
            list.join("\n")
        );
    }
    anyhow!(
        "no Roblox Studio session answered on {}:{} within {}s. Check that:\n  \
         - Studio is open with a place loaded (in Edit mode, not play-testing)\n  \
         - the Wormhole plugin is installed (`wormhole plugin install`, then restart Studio)\n  \
         - Studio was allowed to let Wormhole make HTTP requests to localhost (asked once, the first time)",
        options.bind,
        options.port,
        options.connect_timeout.as_secs()
    )
}

/// Validates an incoming request and handles the ones that need no state.
fn accept(mut request: Request) -> Option<Incoming> {
    let header = |request: &Request, name: &str| {
        request
            .headers()
            .iter()
            .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str().to_string())
    };

    // Browsers attach these; Studio does not. Refusing them keeps web pages out.
    let from_browser = header(&request, "Origin").is_some_and(|o| o.starts_with("http"))
        || header(&request, "Sec-Fetch-Mode").is_some();
    if from_browser {
        respond_json(request, 403, r#"{"error":"forbidden"}"#);
        return None;
    }

    let path = request
        .url()
        .split('?')
        .next()
        .unwrap_or_default()
        .to_string();
    match (request.method(), path.as_str()) {
        (Method::Get, "/wormhole/info") => {
            let body = json!({
                "wormhole": true,
                "version": env!("CARGO_PKG_VERSION"),
                "protocol": PROTOCOL_VERSION,
            });
            respond_json(request, 200, &body.to_string());
            None
        }
        (Method::Post, "/wormhole/poll") | (Method::Post, "/wormhole/result") => {
            if header(&request, "X-Wormhole").is_none() {
                respond_json(request, 403, r#"{"error":"missing X-Wormhole header"}"#);
                return None;
            }
            let mut body = String::new();
            if request.as_reader().read_to_string(&mut body).is_err() {
                respond_json(request, 400, r#"{"error":"unreadable body"}"#);
                return None;
            }
            if path == "/wormhole/poll" {
                match serde_json::from_str::<SessionInfo>(&body) {
                    Ok(session) if !session.session_id.is_empty() => {
                        Some(Incoming::Poll(request, session))
                    }
                    _ => {
                        respond_json(request, 400, r#"{"error":"invalid poll"}"#);
                        None
                    }
                }
            } else {
                match serde_json::from_str::<Value>(&body) {
                    Ok(value) => Some(Incoming::Result(request, value)),
                    Err(_) => {
                        respond_json(request, 400, r#"{"error":"invalid result"}"#);
                        None
                    }
                }
            }
        }
        _ => {
            respond_json(request, 404, r#"{"error":"not found"}"#);
            None
        }
    }
}

fn respond_json(request: Request, status: u16, body: &str) {
    let header = Header::from_bytes("Content-Type", "application/json").expect("static header");
    let response = Response::from_string(body)
        .with_status_code(status)
        .with_header(header);
    let _ = request.respond(response);
}

fn release(held: &mut Vec<(Request, SessionInfo, Instant)>) {
    for (request, _, _) in held.drain(..) {
        respond_json(request, 200, r#"{"command":null}"#);
    }
}

/// Binds the port, waiting in line if another wormhole command holds it.
fn bind(options: &BridgeOptions) -> Result<Server> {
    let address: SocketAddr = (options.bind.as_str(), options.port)
        .to_socket_addrs()
        .with_context(|| format!("invalid bind address {}", options.bind))?
        .next()
        .context("bind address resolved to nothing")?;
    let started = Instant::now();
    let mut announced = false;
    loop {
        match TcpListener::bind(address) {
            Ok(listener) => {
                return Server::from_listener(listener, None)
                    .map_err(|error| anyhow!("could not start the local HTTP server: {error}"));
            }
            Err(error) if error.kind() == ErrorKind::AddrInUse => {
                if !is_wormhole(address) {
                    bail!(
                        "port {} is used by another program. Free it, or use another port with \
                         --port/WORMHOLE_PORT (the plugin must be rebuilt to poll it)",
                        options.port
                    );
                }
                if started.elapsed() > options.queue_timeout {
                    bail!(
                        "another wormhole command kept port {} busy for {}s",
                        options.port,
                        options.queue_timeout.as_secs()
                    );
                }
                if !announced && !options.quiet {
                    println!(
                        "Another wormhole command is talking to Studio; waiting for it to finish..."
                    );
                    announced = true;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(error) => {
                return Err(error).with_context(|| format!("could not listen on {address}"));
            }
        }
    }
}

/// Asks whatever holds the port whether it is a wormhole command.
fn is_wormhole(address: SocketAddr) -> bool {
    let attempt = || -> std::io::Result<String> {
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(500))?;
        stream.set_read_timeout(Some(Duration::from_millis(1000)))?;
        stream.write_all(
            b"GET /wormhole/info HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        )?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        Ok(response)
    };
    match attempt() {
        Ok(response) => response.contains("\"wormhole\":true"),
        // A wormhole command that is busy still accepts connections; anything
        // that times out without answering is treated as a busy wormhole.
        Err(error) => matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
    }
}

fn random_id() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        bytes.copy_from_slice(&nanos.to_le_bytes());
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sticky_file() -> PathBuf {
    std::env::temp_dir().join("wormhole-sessions.json")
}

fn load_sticky(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(sticky_file()).ok()?;
    let map: HashMap<String, String> = serde_json::from_str(&text).ok()?;
    map.get(key).cloned()
}

fn save_sticky(key: &str, session_id: &str) {
    let mut map: HashMap<String, String> = std::fs::read_to_string(sticky_file())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    if map.get(key).map(String::as_str) == Some(session_id) {
        return;
    }
    if map.len() > 200 {
        map.clear();
    }
    map.insert(key.to_string(), session_id.to_string());
    if let Ok(text) = serde_json::to_string(&map) {
        let _ = std::fs::write(sticky_file(), text);
    }
}
