use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::sync::Once;
use std::time::Duration;

use anyhow::Context;
use portable_pty::{native_pty_system, Child, CommandBuilder, ExitStatus, MasterPty, PtySize};

use crate::paste_filter::{Dialect, DropStore, InputFilter};
use crate::paste_store::PastesStore;

const READ_BUFFER_BYTES: usize = 8192;
const EXIT_POLL: Duration = Duration::from_millis(50);
const OUTPUT_GRACE: Duration = Duration::from_millis(200);
const OUTPUT_CLOSE_WAIT: Duration = Duration::from_millis(300);
const FALLBACK_SIZE: (u16, u16) = (80, 24);

static PANIC_HOOK: Once = Once::new();

pub(crate) fn run(command: &Command, project_dir: &Path) -> anyhow::Result<u32> {
    let size = crossterm::terminal::size().unwrap_or(FALLBACK_SIZE);
    let pair = native_pty_system()
        .openpty(pty_size(size))
        .context("failed to open a pseudoterminal")?;
    let _raw = RawMode::enter()?;
    let mut child = pair
        .slave
        .spawn_command(command_builder(command)?)
        .context("failed to start the session process")?;
    drop(pair.slave);
    let reader = pair.master.try_clone_reader()?;
    let writer = pair.master.take_writer()?;
    let master = pair.master;

    let output_done = spawn_output_pump(reader);
    spawn_input_pump(writer, project_dir.to_path_buf());
    let status = wait_forwarding_resize(child.as_mut(), master.as_ref(), size)?;
    finish_output(output_done, master);
    Ok(status.exit_code())
}

struct RawMode;

impl RawMode {
    fn enter() -> anyhow::Result<Self> {
        install_panic_hook();
        console::save_modes();
        crossterm::terminal::enable_raw_mode().context("failed to enable raw mode")?;
        let guard = Self;
        console::enable_vt()?;
        Ok(guard)
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        restore_terminal();
    }
}

fn install_panic_hook() {
    PANIC_HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_terminal();
            previous(info);
        }));
    });
}

fn restore_terminal() {
    let _ = crossterm::terminal::disable_raw_mode();
    console::restore();
}

fn command_builder(command: &Command) -> anyhow::Result<CommandBuilder> {
    let mut builder = CommandBuilder::new(command.get_program());
    builder.args(command.get_args());
    for (key, value) in command.get_envs() {
        match value {
            Some(value) => builder.env(key, value),
            None => builder.env_remove(key),
        }
    }
    let cwd: PathBuf = match command.get_current_dir() {
        Some(dir) => dir.to_path_buf(),
        None => std::env::current_dir().context("failed to read the working directory")?,
    };
    builder.cwd(cwd);
    Ok(builder)
}

fn pty_size((cols, rows): (u16, u16)) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn spawn_output_pump(mut reader: Box<dyn Read + Send>) -> Receiver<()> {
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        pump_output(&mut reader, &mut std::io::stdout());
        let _ = done.send(());
    });
    finished
}

fn pump_output(reader: &mut dyn Read, out: &mut dyn Write) {
    let mut buf = [0u8; READ_BUFFER_BYTES];
    let mut open = true;
    while open {
        open = match reader.read(&mut buf) {
            Ok(read) if read > 0 => write_flushed(out, &buf[..read]),
            _ => false,
        };
    }
}

fn spawn_input_pump(mut writer: Box<dyn Write + Send>, project_dir: PathBuf) {
    std::thread::spawn(move || {
        let mut filter = InputFilter::new(Dialect::NATIVE);
        let mut store = PastesStore::new(project_dir);
        pump_input(&mut std::io::stdin(), &mut writer, &mut filter, &mut store);
    });
}

fn pump_input(
    input: &mut dyn Read,
    output: &mut dyn Write,
    filter: &mut InputFilter,
    store: &mut impl DropStore,
) {
    let mut buf = [0u8; READ_BUFFER_BYTES];
    let mut open = true;
    while open {
        open = match input.read(&mut buf) {
            Ok(read) if read > 0 => forward(&buf[..read], output, filter, store),
            _ => false,
        };
    }
}

fn forward(
    chunk: &[u8],
    output: &mut dyn Write,
    filter: &mut InputFilter,
    store: &mut impl DropStore,
) -> bool {
    let fed = filter.feed(chunk, store);
    for event in &fed.events {
        log::debug!("{}", event.line());
    }
    write_flushed(output, &fed.output)
}

fn write_flushed(out: &mut dyn Write, bytes: &[u8]) -> bool {
    out.write_all(bytes).and_then(|()| out.flush()).is_ok()
}

fn wait_forwarding_resize(
    child: &mut dyn Child,
    master: &dyn MasterPty,
    initial: (u16, u16),
) -> anyhow::Result<ExitStatus> {
    let mut last = initial;
    let mut polled = child.try_wait();
    while matches!(polled, Ok(None)) {
        std::thread::sleep(EXIT_POLL);
        last = forward_resize(master, last);
        polled = child.try_wait();
    }
    polled
        .context("failed to wait for the session process")
        .and_then(|status| status.context("the session process did not report an exit status"))
}

fn forward_resize(master: &dyn MasterPty, last: (u16, u16)) -> (u16, u16) {
    let now = crossterm::terminal::size().unwrap_or(last);
    let applied = now != last && master.resize(pty_size(now)).is_ok();
    if applied {
        now
    } else {
        last
    }
}

fn finish_output(done: Receiver<()>, master: Box<dyn MasterPty + Send>) {
    if done.recv_timeout(OUTPUT_GRACE).is_err() {
        drop(master);
        let _ = done.recv_timeout(OUTPUT_CLOSE_WAIT);
    }
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "Win32 console mode calls on the process's own standard handles; every block carries a SAFETY comment"
)]
mod console {
    use std::sync::Mutex;

    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, CONSOLE_MODE, ENABLE_VIRTUAL_TERMINAL_INPUT,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, STD_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };

    const STREAMS: [(STD_HANDLE, CONSOLE_MODE); 2] = [
        (STD_INPUT_HANDLE, ENABLE_VIRTUAL_TERMINAL_INPUT),
        (STD_OUTPUT_HANDLE, ENABLE_VIRTUAL_TERMINAL_PROCESSING),
    ];

    static ORIGINAL: Mutex<Option<[Option<CONSOLE_MODE>; 2]>> = Mutex::new(None);

    pub(super) fn save_modes() {
        if let Ok(mut saved) = ORIGINAL.lock() {
            *saved = Some(STREAMS.map(|(stream, _)| mode_of(stream)));
        }
    }

    pub(super) fn enable_vt() -> anyhow::Result<()> {
        let original = ORIGINAL
            .lock()
            .ok()
            .and_then(|saved| *saved)
            .unwrap_or([None; 2]);
        let enabled = STREAMS
            .iter()
            .zip(original)
            .all(|(&(stream, flag), mode)| mode.is_some_and(|mode| set_mode(stream, mode | flag)));
        if enabled {
            Ok(())
        } else {
            Err(anyhow::anyhow!("failed to set the console mode"))
        }
    }

    pub(super) fn restore() {
        let saved = ORIGINAL
            .lock()
            .ok()
            .and_then(|mut saved| saved.take())
            .unwrap_or([None; 2]);
        for (&(stream, _), mode) in STREAMS.iter().zip(saved) {
            if let Some(mode) = mode {
                let _ = set_mode(stream, mode);
            }
        }
    }

    fn mode_of(stream: STD_HANDLE) -> Option<CONSOLE_MODE> {
        let mut mode: CONSOLE_MODE = 0;
        // SAFETY: GetStdHandle takes no pointers; the handle belongs to this process and is never closed here.
        let handle = unsafe { GetStdHandle(stream) };
        // SAFETY: `handle` comes from GetStdHandle and `mode` is a valid, writable u32 for the call.
        let read = unsafe { GetConsoleMode(handle, &mut mode) };
        (read != 0).then_some(mode)
    }

    fn set_mode(stream: STD_HANDLE, mode: CONSOLE_MODE) -> bool {
        // SAFETY: GetStdHandle takes no pointers; the handle belongs to this process and is never closed here.
        let handle = unsafe { GetStdHandle(stream) };
        // SAFETY: `handle` comes from GetStdHandle; the call only sets the console mode word.
        unsafe { SetConsoleMode(handle, mode) != 0 }
    }
}

#[cfg(not(windows))]
mod console {
    pub(super) fn save_modes() {}

    pub(super) fn enable_vt() -> anyhow::Result<()> {
        Ok(())
    }

    pub(super) fn restore() {}
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use crate::paste_filter::Imported;
    use std::ffi::OsStr;
    use std::io::Cursor;

    struct NoFiles;

    impl DropStore for NoFiles {
        fn holds_file(&self, _path: &Path) -> bool {
            false
        }

        fn import(&mut self, _source: &Path) -> Option<Imported> {
            None
        }
    }

    #[test]
    fn the_command_keeps_program_arguments_environment_and_directory() {
        let mut command = Command::new("ssh");
        command
            .args(["-t", "host"])
            .env("SET_ME", "1")
            .env_remove("DROP_ME")
            .current_dir("/tmp");

        let builder = command_builder(&command).unwrap();

        let argv: Vec<&OsStr> = builder.get_argv().iter().map(|a| a.as_os_str()).collect();
        assert_eq!(argv, ["ssh", "-t", "host"]);
        assert_eq!(builder.get_env("SET_ME"), Some(OsStr::new("1")));
        assert_eq!(builder.get_env("DROP_ME"), None);
        assert_eq!(
            builder.get_cwd().map(|c| c.as_os_str()),
            Some(OsStr::new("/tmp"))
        );
    }

    #[test]
    fn a_command_without_a_directory_runs_in_the_current_one() {
        let builder = command_builder(&Command::new("ssh")).unwrap();

        assert_eq!(
            builder.get_cwd().map(PathBuf::from),
            Some(std::env::current_dir().unwrap())
        );
    }

    #[test]
    fn input_reaches_the_session_byte_for_byte_when_it_holds_no_paste() {
        let mut input = Cursor::new(b"hello\x03\x1b[A\x1b".to_vec());
        let mut output = Vec::new();
        let mut filter = InputFilter::new(Dialect::Unix);

        pump_input(&mut input, &mut output, &mut filter, &mut NoFiles);

        assert_eq!(output, b"hello\x03\x1b[A\x1b");
    }

    #[test]
    fn output_reaches_the_terminal_byte_for_byte() {
        let mut reader = Cursor::new(b"\x1b[?2004h prompt \xe2\x82\xac".to_vec());
        let mut out = Vec::new();

        pump_output(&mut reader, &mut out);

        assert_eq!(out, b"\x1b[?2004h prompt \xe2\x82\xac");
    }
}
