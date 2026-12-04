//! Differential tests: every `tests/c/*.c` and `tests/cpp/*.cpp` program is compiled natively
//! with the host clang (expected output) and with Cobalt (run under Lune); stdout and the exit
//! code must match.
//!
//! Usage: cargo run -p cobalt-tests [-- [--keep] <filter>...]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn sh(cmd: &mut Command) -> Result<(String, i32), String> {
    let out = cmd.output().map_err(|e| format!("spawn {:?}: {e}", cmd.get_program()))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let code = out.status.code().unwrap_or(-1);
    if code < 0 || (code != 0 && !out.stderr.is_empty() && stdout.is_empty()) {
        return Err(format!("{stdout}{}", String::from_utf8_lossy(&out.stderr)));
    }
    Ok((stdout, code))
}

fn lune() -> String {
    std::env::var("COBALT_LUNE").unwrap_or_else(|_| "lune".into())
}

struct Outcome {
    name: String,
    ok: bool,
    detail: String,
}

fn run_test(root: &Path, src: &Path, opt: &str, keep: bool) -> Outcome {
    let stem = src.file_stem().unwrap().to_string_lossy().into_owned();
    let name = if opt == "-O2" { stem.clone() } else { format!("{stem}{}", opt.replace('-', "_")) };
    let cxx = src.extension().is_some_and(|e| e == "cpp");
    let dir = root.join("target/cobalt-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let fail = |d: String| Outcome { name: name.clone(), ok: false, detail: d };

    // native
    let bin = dir.join(format!("{name}.native"));
    let cc = if cxx { "clang++" } else { "clang" };
    let mut native = Command::new(cc);
    native.args(["-O2", "-w", "-o"]).arg(&bin).arg(src).arg("-lm");
    if let Err(e) = sh(&mut native) {
        return fail(format!("native build failed:\n{e}"));
    }
    let expected = match sh(&mut Command::new(&bin)) {
        Ok(r) => r,
        Err(e) => return fail(format!("native run failed:\n{e}")),
    };

    // cobalt
    let out = dir.join(format!("{name}.luau"));
    let cobalt = root.join("target/debug/cobalt");
    let mut build = Command::new(&cobalt);
    build.arg("build").arg(src).arg("-o").arg(&out).arg("-w").arg(opt);
    if keep {
        build.arg("--keep-ll");
    }
    match build.output() {
        Ok(o) if o.status.success() => {}
        Ok(o) => return fail(format!("cobalt build failed:\n{}", String::from_utf8_lossy(&o.stderr))),
        Err(e) => return fail(format!("cobalt: {e}")),
    }
    let runner = dir.join(format!("{name}.run.luau"));
    std::fs::write(
        &runner,
        format!(
            "local process = require(\"@lune/process\")\nlocal stdio = require(\"@lune/stdio\")\nlocal M = require(\"./{name}\")\nlocal ok, r = pcall(M.main)\nif not ok then\n\tif type(r) == \"table\" and r.cobalt_exit ~= nil then process.exit(r.cobalt_exit) end\n\tstdio.ewrite(tostring(r) .. \"\\n\")\n\tprocess.exit(101)\nend\nprocess.exit(r or 0)\n"
        ),
    )
    .unwrap();
    let got = Command::new(lune()).arg("run").arg(&runner).current_dir(root).output();
    let got = match got {
        Ok(o) => (String::from_utf8_lossy(&o.stdout).to_string(), o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stderr).to_string()),
        Err(e) => return fail(format!("lune: {e}")),
    };
    if got.0 == expected.0 && got.1 == expected.1 {
        Outcome { name, ok: true, detail: String::new() }
    } else {
        let el: Vec<&str> = expected.0.lines().collect();
        let gl: Vec<&str> = got.0.lines().collect();
        let mut d = String::new();
        let first = (0..el.len().max(gl.len())).find(|i| el.get(*i) != gl.get(*i));
        if let Some(i) = first {
            d += &format!("first difference at line {}:\n  expected: {:?}\n  got:      {:?}\n", i + 1, el.get(i), gl.get(i));
        }
        if got.1 != expected.1 {
            d += &format!("exit code: expected {}, got {}\n", expected.1, got.1);
        }
        if !got.2.trim().is_empty() {
            d += &format!("stderr: {}\n", got.2.trim());
        }
        fail(d)
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let keep = args.iter().any(|a| a == "--keep");
    let filters: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let mut opts: Vec<String> = args.iter().filter_map(|a| a.strip_prefix("--opt=").map(|s| s.to_string())).collect();
    if opts.is_empty() {
        opts.push("-O2".into());
    }
    let root = root();
    // build the compiler first
    let st = Command::new("cargo").args(["build", "-q", "-p", "cobalt"]).current_dir(&root).status().unwrap();
    assert!(st.success(), "building cobalt failed");
    let mut tests: Vec<PathBuf> = vec![];
    for dir in ["tests/c", "tests/cpp"] {
        if let Ok(rd) = std::fs::read_dir(root.join(dir)) {
            for e in rd.flatten() {
                let p = e.path();
                if matches!(p.extension().and_then(|e| e.to_str()), Some("c" | "cpp")) {
                    tests.push(p);
                }
            }
        }
    }
    tests.sort();
    tests.retain(|t| filters.is_empty() || filters.iter().any(|f| t.to_string_lossy().contains(f.as_str())));
    let jobs: Vec<(PathBuf, String)> = tests.iter().flat_map(|t| opts.iter().map(move |o| (t.clone(), o.clone()))).collect();
    let results = Mutex::new(vec![]);
    let next = Mutex::new(0usize);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let i = {
                    let mut n = next.lock().unwrap();
                    let i = *n;
                    *n += 1;
                    i
                };
                let Some((t, o)) = jobs.get(i) else { break };
                let r = run_test(&root, t, o, keep);
                println!("{} {}", if r.ok { "ok  " } else { "FAIL" }, r.name);
                results.lock().unwrap().push(r);
            });
        }
    });
    let results = results.into_inner().unwrap();
    let failed: Vec<&Outcome> = results.iter().filter(|r| !r.ok).collect();
    for f in &failed {
        println!("\n--- {} ---\n{}", f.name, f.detail);
    }
    println!("\n{} passed, {} failed", results.len() - failed.len(), failed.len());
    std::process::exit(if failed.is_empty() { 0 } else { 1 });
}
