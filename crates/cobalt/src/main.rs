//! `cobalt`: compile C and C++ to a Luau ModuleScript.
//!
//! ```text
//! cobalt build [options] <files...> [-o out.luau]   compile and link
//! cobalt run [options] <files...> [-- args]        compile, then run main() under Lune
//! cobalt setup                                     fetch libc++ (done automatically on first use)
//! ```
//!
//! Inputs may be C/C++ sources, LLVM IR (`.ll`), Cobalt objects (`.o`, which hold IR) and
//! archives (`.a`).

use std::path::{Path, PathBuf};
use std::process::Command;

mod driver;

fn usage() -> ! {
    eprintln!(
        "usage: cobalt <build|run> [options] <files...>
       cobalt setup     fetch libc++ for C++ programs (otherwise done on first use)

options:
  -o <file>          output path (default: out/<first input>.luau)
  -O0 | -O1 | -O2 | -O3 | -Os | -Oz
                     clang optimization level (default -O2)
  -I<dir> -D<m> -U<m> -std=<s> -f<flag> -W<flag>
                     passed to clang
  --no-minify        readable output (optimized builds are minified by default)
  --minify           minify -O0/-O1 builds too
  --stack-size <n>   shadow stack size in bytes (default 1 MiB)
  --keep-ll          keep the intermediate .ll files next to the output
  --nostdlib         don't link Cobalt's C library
  -v                 print the commands being run"
    );
    std::process::exit(2)
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    // invoked as a compiler driver (cobalt-cc / cobalt-c++)
    let prog = Path::new(&argv[0]).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if prog.starts_with("cobalt-cc") || prog.starts_with("cobalt-c++") || prog.starts_with("cobalt-clang") {
        std::process::exit(driver::cc_main(&argv[1..], prog.contains("++")));
    }
    let Some(cmd) = argv.get(1) else { usage() };
    match cmd.as_str() {
        "build" | "run" => {}
        "setup" => match driver::setup(true) {
            Ok(()) => {
                eprintln!("cobalt: libc++ is ready in {}", driver::llvm_dir().display());
                return;
            }
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        },
        "cc" => std::process::exit(driver::cc_main(&argv[2..], false)),
        "c++" => std::process::exit(driver::cc_main(&argv[2..], true)),
        "-h" | "--help" | "help" => usage(),
        _ => usage(),
    }
    let mut opts = driver::BuildOpts::default();
    let mut run_args: Vec<String> = vec![];
    let mut i = 2;
    while i < argv.len() {
        let a = &argv[i];
        match a.as_str() {
            "--" => {
                run_args = argv[i + 1..].to_vec();
                break;
            }
            "-o" => {
                i += 1;
                opts.out = Some(PathBuf::from(argv.get(i).unwrap_or_else(|| usage())));
            }
            "--no-minify" => opts.minify = Some(false),
            "--minify" => opts.minify = Some(true),
            "--keep-ll" => opts.keep_ll = true,
            "--nostdlib" | "-nostdlib" => opts.nostdlib = true,
            "-v" => opts.verbose = true,
            "--stack-size" => {
                i += 1;
                opts.stack_size = argv.get(i).and_then(|s| s.parse().ok()).unwrap_or_else(|| usage());
            }
            s if s.starts_with("-O") => opts.opt = s.to_string(),
            s if s.starts_with('-') => opts.clang_args.push(s.to_string()),
            s => opts.inputs.push(PathBuf::from(s)),
        }
        i += 1;
    }
    if opts.inputs.is_empty() {
        usage();
    }
    let out = match driver::build(&opts) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };
    if cmd == "run" {
        std::process::exit(run_lune(&out, &run_args));
    }
}

/// Run `main` of a compiled module under Lune.
fn run_lune(module: &Path, _args: &[String]) -> i32 {
    let runner = module.with_extension("run.luau");
    let name = module.file_stem().unwrap().to_string_lossy();
    let src = format!(
        "local M = require(\"./{name}\")\nlocal ok, err = pcall(M.main)\nif not ok then\n\tif type(err) == \"table\" and err.cobalt_exit ~= nil then\n\t\tprocess.exit(err.cobalt_exit)\n\tend\n\terror(err, 0)\nend\nif type(err) == \"number\" then process.exit(err) end\n"
    );
    let src = format!("local process = require(\"@lune/process\")\n{src}");
    std::fs::write(&runner, src).unwrap();
    let lune = std::env::var("COBALT_LUNE").unwrap_or_else(|_| "lune".into());
    let status = Command::new(lune).arg("run").arg(&runner).status();
    let _ = std::fs::remove_file(&runner);
    match status {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("error: could not run lune: {e}");
            1
        }
    }
}
