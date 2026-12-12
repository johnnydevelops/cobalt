//! `cobalt`: compile C and C++ to a Luau ModuleScript.
//!
//! ```text
//! cobalt <files or folders...> [-o out.luau]   compile and link (Luau to stdout without -o)
//! cobalt run <files or folders...> [-- args]   compile, then run main() under Lune
//! cobalt setup                                 fetch libc++ (done automatically on first use)
//! cobalt cc / cobalt c++ ...                   clang-compatible compiler driver (for make/CMake)
//! ```
//!
//! Inputs may be C/C++ sources, folders of them, LLVM IR (`.ll`), Cobalt objects (`.o`, which
//! hold IR) and archives (`.a`).

use std::path::{Path, PathBuf};
use std::process::Command;

mod driver;

fn usage() -> ! {
    eprintln!(
        "Cobalt: compile C and C++ to Luau

usage:
  cobalt file.c > file.luau                compile to stdout
  cobalt file.c -o file.luau               compile to a file
  cobalt src/ -o game.luau                 compile every C/C++ file in a folder
  cobalt main.c lib/ -o app.luau           any mix of files and folders
  cobalt run file.c                        compile, then run main() under Lune
  cobalt setup                             fetch libc++ (otherwise done on first C++ build)
  cobalt cc ... / cobalt c++ ...           clang-compatible driver for make and CMake
  cobalt ld -r / objcopy / nm ...          partial links, symbol hiding and listing for
                                           Cobalt objects (as `ld -r`, `objcopy -G`, `nm`)

options:
  -o, --out <file>   output file (default: stdout)
  -O0 | -O1 | -O2 | -O3 | -Os | -Oz
                     optimization level (default -O2)
  -I<dir> -D<m> -U<m> -std=<s> -f<flag> -W<flag> -w
                     passed to clang (folders add their header folders to -I)
  --exclude <name>   leave out files or folders with this name when reading folders
  --no-minify        readable output (optimized builds are minified by default)
  --minify           minify -O0/-O1 builds too
  --stack-size <n>   shadow stack size in bytes (default 1 MiB)
  --nostdlib         don't link Cobalt's C library
  --posix            link musl and Cobalt's POSIX kernel (files, pipes, poll, threads...)
                     instead of the small C library (COBALT_POSIX=1 for cobalt-cc)
  --profile-generate count calls and loop iterations; the program's
                     _G.COBALT_PROFILE_DUMP() returns a profile (COBALT_PROFILE_GENERATE=1)
  --native-profile=<file>
                     only the profile's functions are @native: the rest are interpreted,
                     leaving the host's native code budget to hot code
  --native-coverage=<pct>
                     only the functions doing this share of the profile's work (default 100)
  --native-budget=<MB>
                     at most this much native code (estimated) for the profile's functions:
                     those doing the most work for their size first
  --keep-ll          keep the intermediate .ll files next to the output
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
    // binutils for Cobalt objects (as `cobalt-ld` etc., or `cobalt ld ...`)
    let tool = prog.strip_prefix("cobalt-").map(String::from).or_else(|| argv.get(1).cloned());
    let rest = if prog.starts_with("cobalt-") { &argv[1..] } else { argv.get(2..).unwrap_or(&[]) };
    match tool.as_deref() {
        Some("ld") => std::process::exit(driver::ld_main(rest)),
        Some("objcopy") => std::process::exit(driver::objcopy_main(rest)),
        Some("nm") => std::process::exit(driver::nm_main(rest)),
        _ => {}
    }
    let Some(first) = argv.get(1) else { usage() };
    // subcommands; anything else is an input
    let (cmd, start) = match first.as_str() {
        "build" | "run" => (first.as_str(), 2),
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
        "-V" | "--version" => {
            println!("cobalt {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        _ => ("compile", 1),
    };
    let mut opts = driver::BuildOpts::default();
    let mut run_args: Vec<String> = vec![];
    let mut i = start;
    while i < argv.len() {
        let a = &argv[i];
        match a.as_str() {
            "--" => {
                run_args = argv[i + 1..].to_vec();
                break;
            }
            "-o" | "--out" | "--output" => {
                i += 1;
                opts.out = Some(PathBuf::from(argv.get(i).unwrap_or_else(|| usage())));
            }
            s if s.starts_with("--out=") => opts.out = Some(PathBuf::from(&s[6..])),
            "--exclude" => {
                i += 1;
                opts.exclude.push(argv.get(i).unwrap_or_else(|| usage()).clone());
            }
            "--no-minify" => opts.minify = Some(false),
            "--minify" => opts.minify = Some(true),
            "--keep-ll" => opts.keep_ll = true,
            "--profile-generate" => opts.profile_generate = true,
            s if s.starts_with("--native-profile=") => opts.native_profile = Some(PathBuf::from(&s[17..])),
            s if s.starts_with("--native-coverage=") => opts.native_coverage = s[18..].parse().unwrap_or_else(|_| usage()),
            s if s.starts_with("--native-budget=") => opts.native_budget = Some(s[16..].parse().unwrap_or_else(|_| usage())),
            "--nostdlib" | "-nostdlib" => opts.nostdlib = true,
            "--posix" => opts.posix = true,
            "-v" | "--verbose" => opts.verbose = true,
            "-h" | "--help" => usage(),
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
    if let Err(e) = driver::expand_inputs(&mut opts) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
    let temp_out = cmd == "run" && opts.out.is_none();
    if temp_out {
        opts.out = Some(std::env::temp_dir().join(format!("cobalt-run-{}", std::process::id())).join("main.luau"));
    }
    // plain `cobalt file.c` writes to stdout unless -o is given
    opts.stdout = cmd == "compile" && opts.out.is_none();
    let out = match driver::build(&opts) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };
    if cmd == "run" {
        let code = run_lune(&out, &run_args);
        if temp_out {
            let _ = std::fs::remove_dir_all(out.parent().unwrap());
        }
        std::process::exit(code);
    }
}

/// A Luau string literal.
fn luau_string(s: &str) -> String {
    let mut out = String::from("\"");
    for b in s.bytes() {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(b as char),
            _ => out.push_str(&format!("\\{b}")),
        }
    }
    out.push('"');
    out
}

/// Run `main` of a compiled module under Lune.
fn run_lune(module: &Path, args: &[String]) -> i32 {
    let runner = module.with_extension("run.luau");
    let name = module.file_stem().unwrap().to_string_lossy();
    // the command line, for programs built with --posix (argv[0] is the program's name)
    let argv: Vec<String> = std::iter::once(name.to_string()).chain(args.iter().cloned()).map(|a| luau_string(&a)).collect();
    let set_args = format!("_G.COBALT_ARGS = {{{}}}\n", argv.join(", "));
    let src = format!(
        "local M = require(\"./{name}\")\nlocal ok, err = pcall(M.main)\nif not ok then\n\tif type(err) == \"table\" and err.cobalt_exit ~= nil then\n\t\tprocess.exit(err.cobalt_exit)\n\tend\n\terror(err, 0)\nend\nif type(err) == \"number\" then process.exit(err) end\n"
    );
    let src = format!("local process = require(\"@lune/process\")\n{set_args}{src}");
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
