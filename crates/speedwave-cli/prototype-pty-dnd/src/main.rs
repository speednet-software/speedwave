use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
const DROPS_SUBDIR: &str = ".speedwave/pastes/drops";
const RESIZE_POLL: Duration = Duration::from_millis(200);

static LOG: OnceLock<Mutex<File>> = OnceLock::new();
static DROP_SEQ: AtomicU64 = AtomicU64::new(0);

struct Options {
    project_dir: PathBuf,
    container_root: String,
    command: Vec<String>,
}

fn main() {
    let code = match run() {
        Ok(code) => code,
        Err(err) => {
            let _ = crossterm::terminal::disable_raw_mode();
            log(&format!("fatal: {err:#}"));
            let _ = writeln!(std::io::stderr(), "pty-dnd-poc: {err:#}");
            1
        }
    };
    std::process::exit(code);
}

fn run() -> Result<i32> {
    let options = parse_args()?;
    open_log()?;
    log(&format!(
        "start: project_dir={} container_root={} command={:?}",
        options.project_dir.display(),
        options.container_root,
        options.command
    ));

    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    let pair = native_pty_system()
        .openpty(pty_size(cols, rows))
        .context("openpty")?;

    let mut cmd = CommandBuilder::new(&options.command[0]);
    cmd.args(&options.command[1..]);
    cmd.cwd(std::env::current_dir()?);
    let mut child = pair.slave.spawn_command(cmd).context("spawn child")?;
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader().context("clone reader")?;
    let mut writer = pair.master.take_writer().context("take writer")?;
    let master = pair.master;

    install_panic_hook();
    crossterm::terminal::enable_raw_mode().context("enable raw mode")?;
    enable_vt_console()?;

    std::thread::spawn(move || {
        let mut stdout = std::io::stdout();
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if stdout.write_all(&buf[..n]).is_err() || stdout.flush().is_err() {
                        break;
                    }
                }
            }
        }
        log("child output closed");
    });

    let drops = Drops {
        host_dir: options.project_dir.join(DROPS_SUBDIR),
        container_dir: format!(
            "{}/{}",
            options.container_root.trim_end_matches('/'),
            DROPS_SUBDIR
        ),
    };
    std::thread::spawn(move || {
        let mut filter = InputFilter::new(drops);
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 8192];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let out = filter.feed(&buf[..n]);
                    if writer.write_all(&out).is_err() || writer.flush().is_err() {
                        break;
                    }
                }
            }
        }
        log("stdin closed");
    });

    std::thread::spawn(move || {
        let mut last = (cols, rows);
        loop {
            std::thread::sleep(RESIZE_POLL);
            if let Ok(now) = crossterm::terminal::size() {
                if now != last {
                    log(&format!("resize {}x{} -> {}x{}", last.0, last.1, now.0, now.1));
                    if let Err(err) = master.resize(pty_size(now.0, now.1)) {
                        log(&format!("resize failed: {err}"));
                    }
                    last = now;
                }
            }
        }
    });

    let status = child.wait().context("wait for child")?;
    std::thread::sleep(Duration::from_millis(100));
    let _ = crossterm::terminal::disable_raw_mode();
    let code = status.exit_code() as i32;
    log(&format!("child exited with {code}"));
    Ok(code)
}

fn parse_args() -> Result<Options> {
    let mut project_dir = std::env::current_dir()?;
    let mut container_root = "/workspace".to_string();
    let mut command = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--project-dir" => {
                project_dir = PathBuf::from(args.next().context("--project-dir needs a value")?)
            }
            "--container-root" => {
                container_root = args.next().context("--container-root needs a value")?
            }
            "--" => {
                command.extend(args.by_ref());
            }
            "-h" | "--help" => {
                bail!("usage: pty-dnd-poc [--project-dir DIR] [--container-root /workspace] [-- CMD ARGS...]")
            }
            other => bail!("unknown argument {other}"),
        }
    }
    if command.is_empty() {
        command.push("speedwave".to_string());
    }
    Ok(Options {
        project_dir,
        container_root,
        command,
    })
}

fn open_log() -> Result<()> {
    let path = std::env::var_os("PTY_POC_LOG")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("pty-dnd-poc.log"));
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("open log {}", path.display()))?;
    let _ = LOG.set(Mutex::new(file));
    Ok(())
}

fn log(line: &str) {
    if let Some(file) = LOG.get() {
        if let Ok(mut file) = file.lock() {
            let millis = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let _ = writeln!(file, "{millis} {line}");
        }
    }
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = crossterm::terminal::disable_raw_mode();
        log(&format!("panic: {info}"));
        previous(info);
    }));
}

#[cfg(windows)]
fn enable_vt_console() -> Result<()> {
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_VIRTUAL_TERMINAL_INPUT,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    // SAFETY: plain Win32 console calls on the process's own standard handles.
    unsafe {
        for (which, flag) in [
            (STD_INPUT_HANDLE, ENABLE_VIRTUAL_TERMINAL_INPUT),
            (STD_OUTPUT_HANDLE, ENABLE_VIRTUAL_TERMINAL_PROCESSING),
        ] {
            let handle = GetStdHandle(which);
            let mut mode = 0u32;
            if GetConsoleMode(handle, &mut mode) == 0 {
                bail!("GetConsoleMode failed for handle {which}");
            }
            if SetConsoleMode(handle, mode | flag) == 0 {
                bail!("SetConsoleMode failed for handle {which}");
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn enable_vt_console() -> Result<()> {
    Ok(())
}

struct Drops {
    host_dir: PathBuf,
    container_dir: String,
}

struct InputFilter {
    drops: Drops,
    pending: Vec<u8>,
    in_paste: bool,
    paste: Vec<u8>,
}

impl InputFilter {
    fn new(drops: Drops) -> Self {
        Self {
            drops,
            pending: Vec::new(),
            in_paste: false,
            paste: Vec::new(),
        }
    }

    fn feed(&mut self, data: &[u8]) -> Vec<u8> {
        if data.len() > 1 {
            log(&format!("stdin chunk ({} bytes): {}", data.len(), data.escape_ascii()));
        }
        let whole_chunk = self.pending.is_empty() && !self.in_paste;
        self.pending.extend_from_slice(data);
        let mut out = Vec::new();
        loop {
            if !self.in_paste {
                if let Some(i) = find(&self.pending, PASTE_START) {
                    out.extend_from_slice(&self.pending[..i]);
                    self.pending.drain(..i + PASTE_START.len());
                    self.in_paste = true;
                    continue;
                }
                let keep = partial_suffix(&self.pending, PASTE_START);
                let keep = if keep >= 3 { keep } else { 0 };
                let emit: Vec<u8> = self.pending.drain(..self.pending.len() - keep).collect();
                if whole_chunk && keep == 0 && looks_like_typed_paths(&emit) {
                    if let Some(rewritten) = self.rewrite(&emit, "unbracketed") {
                        out.extend_from_slice(rewritten.as_bytes());
                        break;
                    }
                }
                out.extend_from_slice(&emit);
                break;
            }
            if let Some(j) = find(&self.pending, PASTE_END) {
                self.paste.extend_from_slice(&self.pending[..j]);
                self.pending.drain(..j + PASTE_END.len());
                self.in_paste = false;
                let body = std::mem::take(&mut self.paste);
                out.extend_from_slice(PASTE_START);
                match self.rewrite(&body, "bracketed") {
                    Some(rewritten) => out.extend_from_slice(rewritten.as_bytes()),
                    None => out.extend_from_slice(&body),
                }
                out.extend_from_slice(PASTE_END);
                continue;
            }
            let keep = partial_suffix(&self.pending, PASTE_END);
            let moved: Vec<u8> = self.pending.drain(..self.pending.len() - keep).collect();
            self.paste.extend_from_slice(&moved);
            break;
        }
        out
    }

    fn rewrite(&self, body: &[u8], kind: &str) -> Option<String> {
        let text = match std::str::from_utf8(body) {
            Ok(text) => text,
            Err(_) => {
                log(&format!("{kind} paste: not utf-8, left as is"));
                return None;
            }
        };
        log(&format!("{kind} paste body: {}", text.escape_debug()));
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        let lead = &text[..text.len() - text.trim_start().len()];
        let tail = &text[text.trim_end().len()..];
        let Some(tokens) = split_paths(trimmed) else {
            log(&format!("{kind} paste: could not split into tokens"));
            return None;
        };
        let mut sources = Vec::new();
        for token in &tokens {
            let path = PathBuf::from(strip_file_url(token));
            if !path.is_absolute() || !path.is_file() {
                log(&format!(
                    "{kind} paste: token {:?} is not an existing absolute file, left as is",
                    token
                ));
                return None;
            }
            sources.push(path);
        }
        let mut replaced = Vec::new();
        for source in &sources {
            match self.copy_in(source) {
                Ok(container_path) => {
                    log(&format!(
                        "{kind} paste: copied {} -> {container_path}",
                        source.display()
                    ));
                    replaced.push(container_path);
                }
                Err(err) => {
                    log(&format!("{kind} paste: copy of {} failed: {err:#}", source.display()));
                    return None;
                }
            }
        }
        let result = format!("{lead}{}{tail}", replaced.join(" "));
        log(&format!("{kind} paste rewritten to: {}", result.escape_debug()));
        Some(result)
    }

    fn copy_in(&self, source: &Path) -> Result<String> {
        fs::create_dir_all(&self.drops.host_dir)
            .with_context(|| format!("create {}", self.drops.host_dir.display()))?;
        let millis = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let seq = DROP_SEQ.fetch_add(1, Ordering::Relaxed);
        let base = source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let name = format!("{millis}-{seq}-{}", sanitize(&base));
        fs::copy(source, self.drops.host_dir.join(&name))
            .with_context(|| format!("copy {}", source.display()))?;
        Ok(format!("{}/{name}", self.drops.container_dir))
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn partial_suffix(data: &[u8], marker: &[u8]) -> usize {
    (1..marker.len())
        .rev()
        .find(|&k| data.len() >= k && data[data.len() - k..] == marker[..k])
        .unwrap_or(0)
}

fn looks_like_typed_paths(data: &[u8]) -> bool {
    if data.len() < 2 || data.iter().any(|&b| b < 0x20) {
        return false;
    }
    let first = data.iter().position(|b| !b.is_ascii_whitespace());
    match first {
        Some(i) if matches!(data[i], b'/' | b'\'' | b'"') => true,
        Some(i) => cfg!(windows) && data.get(i + 1) == Some(&b':'),
        None => false,
    }
}

#[cfg(not(windows))]
fn split_paths(text: &str) -> Option<Vec<String>> {
    shlex::split(text)
}

#[cfg(windows)]
fn split_paths(text: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for ch in text.chars() {
        match ch {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if quoted {
        return None;
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    Some(tokens)
}

fn strip_file_url(token: &str) -> String {
    match token.strip_prefix("file://") {
        Some(rest) => percent_decode(rest),
        None => token.to_string(),
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(v) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}
