use std::fmt;
use std::io::{self, Read};
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::client::{Client, ClientError};
use crate::server_env::server_environment;

pub(crate) const PASSWORD_ENV: &str = "OPENCODE_PASSWORD";
const CONFIG_ENV: &str = "OPENCODE_CONFIG_CONTENT";
const FALLBACK_PASSWORD_ENV: &str = "OPENCODE_SERVER_PASSWORD";
const PROVIDER_KEY_ENVS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_CUSTOM_HEADERS",
    "OPENAI_API_KEY",
    "OPENROUTER_API_KEY",
];
const POLL_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartError {
    NoPort,
    NoPassword,
    Spawn(io::ErrorKind),
    Exited(Option<i32>),
    Rejected,
    NotReady,
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPort => write!(f, "could not reserve a local port for OpenCode"),
            Self::NoPassword => write!(f, "could not draw a password for OpenCode"),
            Self::Spawn(kind) => write!(f, "could not start OpenCode: {kind}"),
            Self::Exited(Some(code)) => {
                write!(f, "OpenCode exited with code {code} before it was ready")
            }
            Self::Exited(None) => write!(f, "OpenCode exited before it was ready"),
            Self::Rejected => write!(f, "OpenCode did not accept the adapter's credentials"),
            Self::NotReady => write!(f, "OpenCode did not list its providers in time"),
        }
    }
}

impl std::error::Error for StartError {}

pub(crate) struct Server {
    child: Child,
}

pub(crate) struct Launch<'a> {
    pub binary: &'a Path,
    pub working_dir: &'a Path,
    pub home: &'a str,
    pub config: &'a Value,
    pub expected_providers: Vec<String>,
    pub ready_timeout: Duration,
}

impl Server {
    pub(crate) fn start(launch: &Launch<'_>) -> Result<(Self, Client), StartError> {
        let port = free_port()?;
        let password = draw_password()?;
        let mut server = Self::spawn(launch, port, &password)?;
        let client = Client::new(port, &password);
        match server.wait_ready(&client, launch) {
            Ok(()) => Ok((server, client)),
            Err(error) => {
                server.kill();
                Err(error)
            }
        }
    }

    pub(crate) fn exited(&mut self) -> Option<ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    pub(crate) fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn spawn(launch: &Launch<'_>, port: u16, password: &str) -> Result<Self, StartError> {
        // SSOT-allow: the adapter is a standalone crate in the harness container and cannot use the runtime's spawn helpers.
        let mut command = Command::new(launch.binary);
        command
            .args([
                "serve",
                "--hostname",
                "127.0.0.1",
                "--port",
                &port.to_string(),
            ])
            .current_dir(launch.working_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env(PASSWORD_ENV, password)
            .env(CONFIG_ENV, launch.config.to_string());
        for (name, value) in server_environment(launch.home) {
            command.env(name, value);
        }
        for name in PROVIDER_KEY_ENVS.iter().chain(&[FALLBACK_PASSWORD_ENV]) {
            command.env_remove(name);
        }
        let mut child = command
            .spawn()
            .map_err(|error| StartError::Spawn(error.kind()))?;
        if let Some(stdout) = child.stdout.take() {
            drain(stdout);
        }
        if let Some(stderr) = child.stderr.take() {
            drain(stderr);
        }
        Ok(Self { child })
    }

    fn wait_ready(&mut self, client: &Client, launch: &Launch<'_>) -> Result<(), StartError> {
        let deadline = Instant::now() + launch.ready_timeout;
        loop {
            if let Some(status) = self.exited() {
                return Err(StartError::Exited(status.code()));
            }
            match client.provider_ids() {
                Ok(ids) if launch.expected_providers.iter().all(|p| ids.contains(p)) => {
                    return Ok(())
                }
                Err(ClientError::Unauthorized) => return Err(StartError::Rejected),
                _ => {}
            }
            if Instant::now() >= deadline {
                return Err(StartError::NotReady);
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.kill();
    }
}

fn free_port() -> Result<u16, StartError> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| StartError::NoPort)?;
    listener
        .local_addr()
        .map(|address| address.port())
        .map_err(|_| StartError::NoPort)
}

fn draw_password() -> Result<String, StartError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| StartError::NoPassword)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn drain<R: Read + Send + 'static>(mut stream: R) {
    std::thread::spawn(move || {
        let _ = io::copy(&mut stream, &mut io::sink());
    });
}
