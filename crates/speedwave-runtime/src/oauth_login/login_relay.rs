use super::loopback::{
    accept_any, bind_callback_listeners, read_request_line, write_http_response, CallbackListeners,
    CALLBACK_TIMEOUT,
};
use crate::harness::HarnessPlugin;
use crate::plugin::OAuthRedirectHost;
use crate::runtime::LockedRuntime;
use std::process::Stdio;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const QUERY_MAX_BYTES: usize = 8 * 1024;
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(5);
const DELIVERED_PAGE: &str = "Sign-in sent to Speedwave. You can close this tab.";
const FAILED_PAGE: &str =
    "Speedwave could not pass the sign-in on. Return to the terminal for the next step.";
const WAITING_PAGE: &str = "Waiting for the sign-in.";
const NOT_AN_ADDRESS: &str =
    "that is not a callback address, paste the whole address of the page the browser ended on";
const FORWARD_SCRIPT: &str = r#"IFS= read -r target || exit 1
exec 3<>/dev/tcp/127.0.0.1/"$1" || exit 1
printf 'GET %s HTTP/1.1\r\nHost: 127.0.0.1:%s\r\nConnection: close\r\n\r\n' "$target" "$1" >&3
IFS= read -r -t 30 status <&3 || exit 1
case "$status" in "HTTP/1."[01]" "[23]*) exit 0;; esac
exit 1"#;

/// What the relay of a login callback reports to the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayNotice {
    /// The port of the browser redirect is taken on this computer, so the browser cannot return by itself.
    PortBusy {
        /// The taken port.
        port: u16,
        /// Whether a pasted address can finish the sign-in instead.
        can_paste: bool,
    },
    /// A pasted address was not used; the relay keeps waiting.
    PastedAddressRejected(String),
    /// The callback reached the login in the container.
    Delivered,
    /// The login in the container did not accept the callback.
    DeliveryFailed,
    /// No callback arrived in time.
    TimedOut,
}

/// What a person's terminal gives the relay of a login callback.
pub struct RelayControls<'a> {
    /// Opens the channel of pasted addresses; called only when the browser cannot return by itself.
    pub paste: &'a (dyn Fn() -> Option<mpsc::Receiver<String>> + Sync),
    /// Receives what the relay reports.
    pub notify: &'a (dyn Fn(RelayNotice) + Sync),
}

/// Runs `login` while the browser redirect of the sign-in of `plugin` is passed on to the login in `container`.
///
/// The relay listens on the loopback of this computer only while `login` runs. A plugin without a callback runs `login` alone.
pub fn relay_login_callback<T>(
    plugin: &HarnessPlugin,
    runtime: &LockedRuntime,
    container: &str,
    controls: RelayControls<'_>,
    login: impl FnOnce() -> T,
) -> T {
    let Some(callback) = plugin.login_callback() else {
        return login();
    };
    let forward = ContainerForward { runtime, container };
    let relay = Relay {
        port: callback.port,
        path: &callback.path,
        forward: &forward,
        notify: controls.notify,
        timeout: CALLBACK_TIMEOUT,
    };
    relay.around(controls.paste, login)
}

struct ForwardFailed;

trait Forward: Sync {
    fn forward(&self, port: u16, target: &str) -> Result<(), ForwardFailed>;
}

struct ContainerForward<'a> {
    runtime: &'a LockedRuntime,
    container: &'a str,
}

impl Forward for ContainerForward<'_> {
    fn forward(&self, port: u16, target: &str) -> Result<(), ForwardFailed> {
        let port = port.to_string();
        let argv = ["bash", "-c", FORWARD_SCRIPT, "bash", port.as_str()];
        let mut command = self
            .runtime
            .container_exec_piped(self.container, &argv)
            .map_err(|_| ForwardFailed)?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|_| ForwardFailed)?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = std::io::Write::write_all(&mut stdin, format!("{target}\n").as_bytes());
        }
        match child.wait() {
            Ok(status) if status.success() => Ok(()),
            _ => Err(ForwardFailed),
        }
    }
}

struct Relay<'a> {
    port: u16,
    path: &'a str,
    forward: &'a dyn Forward,
    notify: &'a (dyn Fn(RelayNotice) + Sync),
    timeout: Duration,
}

struct StopOnDrop(CancellationToken);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl Relay<'_> {
    fn around<T>(
        &self,
        open_paste: &(dyn Fn() -> Option<mpsc::Receiver<String>> + Sync),
        login: impl FnOnce() -> T,
    ) -> T {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            log::warn!("login callback relay could not start its runtime");
            return login();
        };
        let (listeners, paste) = match runtime.block_on(bind_callback_listeners(
            OAuthRedirectHost::Loopback,
            self.port,
        )) {
            Ok(listeners) => (Some(listeners), None),
            Err(_) => {
                let paste = open_paste();
                (self.notify)(RelayNotice::PortBusy {
                    port: self.port,
                    can_paste: paste.is_some(),
                });
                (None, paste)
            }
        };
        if listeners.is_none() && paste.is_none() {
            return login();
        }
        let stop = CancellationToken::new();
        std::thread::scope(|scope| {
            let _stop_when_done = StopOnDrop(stop.clone());
            scope.spawn(|| runtime.block_on(self.serve(listeners, paste, &stop)));
            login()
        })
    }

    async fn serve(
        &self,
        listeners: Option<CallbackListeners>,
        mut paste: Option<mpsc::Receiver<String>>,
        stop: &CancellationToken,
    ) {
        tokio::select! {
            () = stop.cancelled() => {}
            () = tokio::time::sleep(self.timeout) => (self.notify)(RelayNotice::TimedOut),
            () = self.until_browser_delivers(listeners.as_ref()) => {}
            () = self.until_paste_delivers(paste.as_mut()) => {}
        }
    }

    async fn until_browser_delivers(&self, listeners: Option<&CallbackListeners>) {
        let Some(listeners) = listeners else {
            return std::future::pending().await;
        };
        loop {
            let Ok((mut stream, _)) =
                accept_any(&listeners.primary, listeners.secondary.as_ref()).await
            else {
                log::warn!("login callback relay stopped accepting connections");
                return std::future::pending().await;
            };
            if self.answer(&mut stream).await {
                return;
            }
        }
    }

    async fn answer(&self, stream: &mut tokio::net::TcpStream) -> bool {
        let line = match tokio::time::timeout(REQUEST_READ_TIMEOUT, read_request_line(stream)).await
        {
            Ok(Ok(line)) => line,
            _ => return false,
        };
        let Some(target) = browser_target(&line, self.path) else {
            let _ = write_http_response(stream, WAITING_PAGE).await;
            return false;
        };
        let delivered = self.deliver(target);
        let page = if delivered {
            DELIVERED_PAGE
        } else {
            FAILED_PAGE
        };
        let _ = write_http_response(stream, page).await;
        delivered
    }

    async fn until_paste_delivers(&self, paste: Option<&mut mpsc::Receiver<String>>) {
        let Some(paste) = paste else {
            return std::future::pending().await;
        };
        while let Some(line) = paste.recv().await {
            match pasted_target(&line, self.port, self.path) {
                Ok(target) => {
                    if self.deliver(&target) {
                        return;
                    }
                }
                Err(reason) => (self.notify)(RelayNotice::PastedAddressRejected(reason)),
            }
        }
        std::future::pending().await
    }

    fn deliver(&self, target: &str) -> bool {
        let delivered = self.forward.forward(self.port, target).is_ok();
        (self.notify)(if delivered {
            RelayNotice::Delivered
        } else {
            RelayNotice::DeliveryFailed
        });
        delivered
    }
}

fn browser_target<'a>(request_line: &'a str, path: &str) -> Option<&'a str> {
    let mut parts = request_line.split(' ');
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || method != "GET" || !version.starts_with("HTTP/1.") {
        return None;
    }
    is_callback_target(target, path).then_some(target)
}

fn is_callback_target(target: &str, path: &str) -> bool {
    let Some(query) = target
        .strip_prefix(path)
        .and_then(|rest| rest.strip_prefix('?'))
    else {
        return false;
    };
    !query.is_empty()
        && query.len() <= QUERY_MAX_BYTES
        && target.bytes().all(|b| b.is_ascii_graphic() && b != b'#')
}

fn pasted_target(input: &str, port: u16, path: &str) -> Result<String, String> {
    let address = input.trim().split('#').next().unwrap_or_default();
    let (scheme, rest) = address
        .split_once("://")
        .ok_or_else(|| NOT_AN_ADDRESS.to_string())?;
    if !scheme.eq_ignore_ascii_case("http") {
        return Err(NOT_AN_ADDRESS.to_string());
    }
    let target_start = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, target) = rest.split_at(target_start);
    let pasted_port = authority
        .rsplit_once(':')
        .and_then(|(_, port)| port.parse::<u16>().ok());
    if pasted_port != Some(port) {
        return Err(format!(
            "the pasted address is not for port {port}, paste the address the browser ended on"
        ));
    }
    if !is_callback_target(target, path) {
        return Err(format!(
            "the pasted address does not end in {path}?..., paste the whole address the browser ended on"
        ));
    }
    Ok(target.to_string())
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on failure are acceptable assertions"
)]
mod tests {
    use super::*;
    use crate::runtime::mock_runtime::MockRuntimeBuilder;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const PATH: &str = "/auth/callback";

    struct Recorder {
        forwarded: Mutex<Vec<(u16, String)>>,
        notices: Mutex<Vec<RelayNotice>>,
        fail_first: Mutex<usize>,
    }

    impl Recorder {
        fn new() -> Self {
            Self::failing(0)
        }

        fn failing(times: usize) -> Self {
            Self {
                forwarded: Mutex::new(Vec::new()),
                notices: Mutex::new(Vec::new()),
                fail_first: Mutex::new(times),
            }
        }

        fn forwarded(&self) -> Vec<(u16, String)> {
            self.forwarded.lock().unwrap().clone()
        }

        fn notices(&self) -> Vec<RelayNotice> {
            self.notices.lock().unwrap().clone()
        }

        fn notify(&self, notice: RelayNotice) {
            self.notices.lock().unwrap().push(notice);
        }

        fn relay<'a>(
            &'a self,
            port: u16,
            timeout: Duration,
            notify: &'a (dyn Fn(RelayNotice) + Sync),
        ) -> Relay<'a> {
            Relay {
                port,
                path: PATH,
                forward: self,
                notify,
                timeout,
            }
        }
    }

    impl Forward for Recorder {
        fn forward(&self, port: u16, target: &str) -> Result<(), ForwardFailed> {
            self.forwarded
                .lock()
                .unwrap()
                .push((port, target.to_string()));
            let mut failures = self.fail_first.lock().unwrap();
            if *failures > 0 {
                *failures -= 1;
                return Err(ForwardFailed);
            }
            Ok(())
        }
    }

    async fn bound() -> (CallbackListeners, u16) {
        let listeners = bind_callback_listeners(OAuthRedirectHost::Loopback, 0)
            .await
            .unwrap();
        let port = listeners.primary.local_addr().unwrap().port();
        (listeners, port)
    }

    async fn browser_get(port: u16, request: &str) -> String {
        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        client.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).await.unwrap();
        response
    }

    fn get(target: &str) -> String {
        format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
    }

    #[tokio::test]
    async fn a_browser_callback_is_passed_on_verbatim_and_ends_the_relay() {
        let (listeners, port) = bound().await;
        let recorder = Recorder::new();
        let notify = |notice| recorder.notify(notice);
        let relay = recorder.relay(port, Duration::from_secs(30), &notify);
        let stop = CancellationToken::new();

        let request = get("/auth/callback?code=a%20b&state=s-1&scope=x+y");
        let (_, response) = tokio::join!(
            relay.serve(Some(listeners), None, &stop),
            browser_get(port, &request)
        );

        assert!(response.contains(DELIVERED_PAGE), "{response}");
        assert_eq!(
            recorder.forwarded(),
            [(
                port,
                "/auth/callback?code=a%20b&state=s-1&scope=x+y".to_string()
            )]
        );
        assert_eq!(recorder.notices(), [RelayNotice::Delivered]);
    }

    #[tokio::test]
    async fn a_request_that_is_not_the_callback_is_answered_and_not_passed_on() {
        let (listeners, port) = bound().await;
        let recorder = Recorder::new();
        let notify = |notice| recorder.notify(notice);
        let relay = recorder.relay(port, Duration::from_secs(30), &notify);
        let stop = CancellationToken::new();
        let long_query = "a".repeat(QUERY_MAX_BYTES + 1);

        let client = async {
            let mut pages = Vec::new();
            for request in [
                get("/favicon.ico"),
                get("/auth/callback"),
                get("/auth/callback?"),
                get("/auth/callbackx?code=1"),
                get("/x/auth/callback?code=1"),
                get("/auth/callback/?code=1"),
                get("/auth/callback?code=1\u{7f}"),
                get("/auth/callback?code=\u{1}1"),
                get(&format!("/auth/callback?{long_query}")),
                "POST /auth/callback?code=1 HTTP/1.1\r\n\r\n".to_string(),
                "GET /auth/callback?code=1\r\n\r\n".to_string(),
                "GET /auth/callback?code=1 a HTTP/1.1\r\n\r\n".to_string(),
                "GET /auth/callback?code=1 HTTP/2\r\n\r\n".to_string(),
                "garbage\r\n\r\n".to_string(),
            ] {
                pages.push(browser_get(port, &request).await);
            }
            stop.cancel();
            pages
        };
        let (_, pages) = tokio::join!(relay.serve(Some(listeners), None, &stop), client);

        for page in pages {
            assert!(page.contains(WAITING_PAGE), "{page}");
        }
        assert_eq!(recorder.forwarded(), []);
        assert_eq!(recorder.notices(), []);
    }

    #[tokio::test]
    async fn a_failed_pass_on_is_reported_and_a_later_callback_still_goes_through() {
        let (listeners, port) = bound().await;
        let recorder = Recorder::failing(1);
        let notify = |notice| recorder.notify(notice);
        let relay = recorder.relay(port, Duration::from_secs(30), &notify);
        let stop = CancellationToken::new();

        let client = async {
            let first = browser_get(port, &get("/auth/callback?code=1")).await;
            let second = browser_get(port, &get("/auth/callback?code=2")).await;
            (first, second)
        };
        let (_, (first, second)) = tokio::join!(relay.serve(Some(listeners), None, &stop), client);

        assert!(first.contains(FAILED_PAGE), "{first}");
        assert!(second.contains(DELIVERED_PAGE), "{second}");
        assert_eq!(
            recorder.notices(),
            [RelayNotice::DeliveryFailed, RelayNotice::Delivered]
        );
    }

    #[tokio::test]
    async fn a_silent_client_does_not_block_the_next_callback() {
        let (listeners, port) = bound().await;
        let recorder = Recorder::new();
        let notify = |notice| recorder.notify(notice);
        let relay = recorder.relay(port, Duration::from_secs(30), &notify);
        let stop = CancellationToken::new();

        let client = async {
            let _silent = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            browser_get(port, &get("/auth/callback?code=1")).await
        };
        let (_, response) = tokio::join!(relay.serve(Some(listeners), None, &stop), client);

        assert!(response.contains(DELIVERED_PAGE), "{response}");
    }

    #[tokio::test]
    async fn the_relay_ends_when_the_login_is_stopped() {
        let (listeners, port) = bound().await;
        let recorder = Recorder::new();
        let notify = |notice| recorder.notify(notice);
        let relay = recorder.relay(port, Duration::from_secs(30), &notify);
        let stop = CancellationToken::new();
        stop.cancel();

        relay.serve(Some(listeners), None, &stop).await;

        assert_eq!(recorder.notices(), []);
    }

    #[tokio::test]
    async fn the_relay_ends_and_says_so_when_no_callback_arrives_in_time() {
        let (listeners, port) = bound().await;
        let recorder = Recorder::new();
        let notify = |notice| recorder.notify(notice);
        let relay = recorder.relay(port, Duration::from_millis(50), &notify);

        relay
            .serve(Some(listeners), None, &CancellationToken::new())
            .await;

        assert_eq!(recorder.notices(), [RelayNotice::TimedOut]);
    }

    fn pasted(port: u16, input: &str) -> Result<String, String> {
        pasted_target(input, port, PATH)
    }

    #[test]
    fn a_pasted_address_yields_its_path_and_query_whatever_the_host() {
        for (input, target) in [
            (
                "http://localhost:1455/auth/callback?code=a&state=b",
                "/auth/callback?code=a&state=b",
            ),
            (
                "  http://127.0.0.1:1455/auth/callback?code=a%2Fb&state=b#frag \n",
                "/auth/callback?code=a%2Fb&state=b",
            ),
            (
                "HTTP://example.test:1455/auth/callback?error=access_denied",
                "/auth/callback?error=access_denied",
            ),
            (
                "http://[::1]:1455/auth/callback?code=1",
                "/auth/callback?code=1",
            ),
        ] {
            assert_eq!(pasted(1455, input).as_deref(), Ok(target), "{input}");
        }
    }

    #[test]
    fn a_pasted_address_for_another_port_or_path_or_without_query_is_refused() {
        for input in [
            "http://localhost:1456/auth/callback?code=a",
            "http://localhost/auth/callback?code=a",
            "http://localhost:/auth/callback?code=a",
            "http://localhost:99999/auth/callback?code=a",
            "http://localhost:1455/callback?code=a",
            "http://localhost:1455/auth/callback/?code=a",
            "http://localhost:1455/auth/callback",
            "http://localhost:1455/auth/callback?",
            "http://localhost:1455?code=a",
            "http://localhost:1455/auth/callback?code=a b",
            "http://localhost:1455/auth/callback?code=\u{1}",
            "http://localhost:1455/auth/callback?code=\u{e9}",
        ] {
            assert!(pasted(1455, input).is_err(), "{input}");
        }
    }

    #[test]
    fn text_that_is_not_an_address_is_refused_without_echoing_it() {
        for input in [
            "",
            "   ",
            "code=a&state=b",
            "/auth/callback?code=a",
            "https://localhost:1455/auth/callback?code=secret-1",
            "ftp://localhost:1455/auth/callback?code=secret-1",
            "localhost:1455/auth/callback?code=secret-1",
        ] {
            let reason = pasted(1455, input).unwrap_err();
            assert!(!reason.contains("secret-1"), "{reason}");
        }
    }

    #[test]
    fn a_pasted_query_over_the_cap_is_refused() {
        let at_cap = format!(
            "http://localhost:1455/auth/callback?{}",
            "a".repeat(QUERY_MAX_BYTES)
        );
        let over = format!("{at_cap}a");

        assert!(pasted(1455, &at_cap).is_ok());
        assert!(pasted(1455, &over).is_err());
    }

    fn run_around<T>(
        recorder: &Recorder,
        port: u16,
        paste: &(dyn Fn() -> Option<mpsc::Receiver<String>> + Sync),
        login: impl FnOnce() -> T,
    ) -> T {
        let notify = |notice| recorder.notify(notice);
        recorder
            .relay(port, Duration::from_secs(30), &notify)
            .around(paste, login)
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    fn wait_until(mut done: impl FnMut() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("the condition did not come true in time");
    }

    #[test]
    fn the_relay_listens_during_the_login_and_not_after_it() {
        let recorder = Recorder::new();
        let port = free_port();

        let during = run_around(&recorder, port, &|| None, || {
            std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
        });

        assert!(during);
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
        assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_ok());
    }

    #[test]
    fn the_relay_is_not_waited_for_when_the_login_ends_first() {
        let recorder = Recorder::new();
        let started = std::time::Instant::now();

        run_around(&recorder, free_port(), &|| None, || ());

        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_taken_port_falls_back_to_the_pasted_address() {
        let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        let recorder = Recorder::new();
        let (sender, receiver) = mpsc::channel(4);
        let receiver = Mutex::new(Some(receiver));

        run_around(&recorder, port, &|| receiver.lock().unwrap().take(), || {
            sender
                .blocking_send(format!("http://localhost:{}/other?code=1", port))
                .unwrap();
            wait_until(|| !recorder.notices().is_empty());
            sender
                .blocking_send(format!(
                    "http://localhost:{port}/auth/callback?code=1&state=2"
                ))
                .unwrap();
            wait_until(|| !recorder.forwarded().is_empty());
        });

        assert_eq!(
            recorder.forwarded(),
            [(port, "/auth/callback?code=1&state=2".to_string())]
        );
        let notices = recorder.notices();
        assert_eq!(
            notices[0],
            RelayNotice::PortBusy {
                port,
                can_paste: true
            }
        );
        assert!(matches!(notices[1], RelayNotice::PastedAddressRejected(_)));
        assert_eq!(notices[2], RelayNotice::Delivered);
        drop(taken);
    }

    #[test]
    fn a_taken_port_without_a_paste_channel_runs_the_login_alone() {
        let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        let recorder = Recorder::new();

        let ran = run_around(&recorder, port, &|| None, || true);

        assert!(ran);
        assert_eq!(
            recorder.notices(),
            [RelayNotice::PortBusy {
                port,
                can_paste: false
            }]
        );
    }

    #[test]
    fn a_login_that_panics_still_stops_the_relay() {
        let recorder = Recorder::new();
        let port = free_port();

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_around(&recorder, port, &|| None, || panic!("login failed"))
        }));

        assert!(result.is_err());
        assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_ok());
    }

    fn container_forward(
        builder: MockRuntimeBuilder,
    ) -> (
        crate::runtime::LockedRuntime,
        crate::runtime::mock_runtime::MockHandles,
    ) {
        builder.build()
    }

    #[test]
    fn the_container_forward_runs_bash_in_the_container_without_the_target_in_the_command() {
        let (runtime, handles) = container_forward(MockRuntimeBuilder::new());
        let forward = ContainerForward {
            runtime: &runtime,
            container: "proj_codex",
        };

        assert!(forward
            .forward(1455, "/auth/callback?code=secret-1")
            .is_ok());

        let calls = handles.exec_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].container, "proj_codex");
        assert_eq!(
            calls[0].argv,
            ["bash", "-c", FORWARD_SCRIPT, "bash", "1455"]
        );
    }

    #[test]
    fn the_container_forward_fails_when_the_command_fails() {
        let (runtime, _) =
            container_forward(MockRuntimeBuilder::new().push_exec_piped_failure("x"));
        let forward = ContainerForward {
            runtime: &runtime,
            container: "proj_codex",
        };

        assert!(forward.forward(1455, "/auth/callback?code=1").is_err());
    }

    #[test]
    fn the_container_forward_fails_when_the_exec_cannot_be_built() {
        let (runtime, _) =
            container_forward(MockRuntimeBuilder::new().with_exec_piped_error("not running"));
        let forward = ContainerForward {
            runtime: &runtime,
            container: "proj_codex",
        };

        assert!(forward.forward(1455, "/auth/callback?code=1").is_err());
    }

    #[cfg(unix)]
    fn run_script_against(status_line: &str, target: &str) -> (bool, String) {
        use std::io::{BufRead, BufReader, Write};

        let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = server.local_addr().unwrap().port();
        let status_line = status_line.to_string();
        let handle = std::thread::spawn(move || {
            let (stream, _) = server.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                request.push_str(&line);
            }
            let mut stream = stream;
            stream
                .write_all(
                    format!("{status_line}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .as_bytes(),
                )
                .unwrap();
            request
        });
        let mut child = std::process::Command::new("bash")
            .args(["-c", FORWARD_SCRIPT, "bash", &port.to_string()])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("{target}\n").as_bytes())
            .unwrap();
        let ok = child.wait().unwrap().success();
        (ok, handle.join().unwrap())
    }

    #[cfg(unix)]
    #[test]
    fn the_forward_script_sends_one_get_with_the_target_and_accepts_a_redirect() {
        let target = "/auth/callback?code=a%22b&state=$(id)&x=`id`;y='z'";

        let (ok, request) = run_script_against("HTTP/1.1 302 Found", target);

        assert!(ok);
        let mut lines = request.lines();
        assert_eq!(
            lines.next(),
            Some(format!("GET {target} HTTP/1.1").as_str())
        );
        assert!(request.contains("Host: 127.0.0.1:"), "{request}");
        assert!(request.contains("Connection: close"), "{request}");
    }

    #[cfg(unix)]
    #[test]
    fn the_forward_script_fails_on_an_error_status() {
        for status in [
            "HTTP/1.1 400 Bad Request",
            "HTTP/1.1 500 Internal Server Error",
            "nonsense",
        ] {
            let (ok, _) = run_script_against(status, "/auth/callback?code=1");

            assert!(!ok, "{status}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_forward_script_fails_when_nothing_listens() {
        let port = free_port();

        let status = std::process::Command::new("bash")
            .args(["-c", FORWARD_SCRIPT, "bash", &port.to_string()])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();

        assert!(!status.success());
    }
}
