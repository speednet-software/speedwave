//! Generates the TypeScript functions that call the Tauri commands.

mod commands;
mod typescript;

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [src_dir, out_file] = args.as_slice() else {
        return fail("usage: speedwave-tauri-commands <tauri src dir> <output .ts file>");
    };
    match generate(Path::new(src_dir), Path::new(out_file)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => fail(&message),
    }
}

fn fail(message: &str) -> ExitCode {
    let _ = writeln!(std::io::stderr(), "{message}");
    ExitCode::FAILURE
}

fn generate(src_dir: &Path, out_file: &Path) -> Result<(), String> {
    let main_rs = read(&src_dir.join("main.rs"))?;
    let commands = commands::read_commands(&main_rs, |module| read_module(src_dir, module))?;
    let typescript = typescript::render(&commands)?;
    std::fs::write(out_file, typescript).map_err(|e| format!("{}: {e}", out_file.display()))
}

fn read_module(src_dir: &Path, module: &[String]) -> Result<String, String> {
    let relative: std::path::PathBuf = module.iter().collect();
    let flat = src_dir.join(relative.with_extension("rs"));
    if flat.is_file() {
        read(&flat)
    } else {
        read(&src_dir.join(relative).join("mod.rs"))
    }
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}
