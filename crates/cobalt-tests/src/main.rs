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

/// A test: one source file, or a `.test` manifest describing a multi-file program.
struct Spec {
    /// what the native build compiles
    inputs: Vec<PathBuf>,
    /// what Cobalt is given (folders stay folders)
    cobalt_inputs: Vec<PathBuf>,
    /// flags for both builds
    flags: Vec<String>,
    /// flags only for the native build (Cobalt finds header folders itself)
    native_flags: Vec<String>,
    exclude: Vec<String>,
    cxx: bool,
    /// built with --posix (musl and the POSIX kernel)
    posix: bool,
}

/// C/C++ sources under a folder, recursively.
fn sources_in(dir: &Path, out: &mut Vec<PathBuf>, headers: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    let mut has_headers = false;
    for p in entries {
        if p.is_dir() {
            sources_in(&p, out, headers);
        } else if matches!(p.extension().and_then(|e| e.to_str()), Some("c" | "cpp" | "cc")) {
            out.push(p);
        } else if matches!(p.extension().and_then(|e| e.to_str()), Some("h" | "hpp")) {
            has_headers = true;
        }
    }
    if has_headers {
        headers.push(dir.to_path_buf());
    }
}

fn spec_of(src: &Path) -> Result<Option<Spec>, String> {
    if src.extension().is_some_and(|e| e != "test") {
        let cxx = src.extension().is_some_and(|e| e == "cpp");
        let posix = src.parent().is_some_and(|d| d.ends_with("posix"));
        return Ok(Some(Spec { inputs: vec![src.to_path_buf()], cobalt_inputs: vec![src.to_path_buf()], flags: vec![], native_flags: vec![], exclude: vec![], cxx, posix }));
    }
    let dir = src.parent().unwrap();
    let text = std::fs::read_to_string(src).map_err(|e| e.to_string())?;
    let mut spec = Spec { inputs: vec![], cobalt_inputs: vec![], flags: vec![], native_flags: vec![], exclude: vec![], cxx: false, posix: false };
    let mut exclude: Vec<String> = vec![];
    for line in text.lines() {
        let line = line.trim();
        let (k, v) = line.split_once(' ').unwrap_or((line, ""));
        match k {
            "require" if !dir.join(v).exists() => return Ok(None),
            "src" => {
                let p = dir.join(v);
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                if let Some(ext) = name.strip_prefix("*.") {
                    let mut fs: Vec<PathBuf> = std::fs::read_dir(p.parent().unwrap())
                        .map_err(|e| e.to_string())?
                        .flatten()
                        .map(|e| e.path())
                        .filter(|f| f.extension().is_some_and(|e| e == ext))
                        .collect();
                    fs.sort();
                    spec.inputs.extend(fs.clone());
                    spec.cobalt_inputs.extend(fs);
                } else {
                    spec.inputs.push(p.clone());
                    spec.cobalt_inputs.push(p);
                }
            }
            // a folder: Cobalt compiles it as a folder; natively, its sources are listed
            "folder" => {
                let p = dir.join(v);
                let mut headers = vec![];
                let mut fs = vec![];
                sources_in(&p, &mut fs, &mut headers);
                spec.inputs.extend(fs);
                spec.native_flags.extend(headers.iter().map(|h| format!("-I{}", h.display())));
                spec.cobalt_inputs.push(p);
            }
            "exclude" => exclude.extend(v.split_whitespace().map(|s| s.to_string())),
            "flag" => spec.flags.push(if let Some(i) = v.strip_prefix("-I") { format!("-I{}", dir.join(i).display()) } else { v.to_string() }),
            "cxx" => spec.cxx = true,
            "posix" => spec.posix = true,
            _ => {}
        }
    }
    spec.inputs.retain(|f| !exclude.iter().any(|x| f.file_name().is_some_and(|n| n.to_string_lossy() == *x)));
    spec.cobalt_inputs.retain(|f| !exclude.iter().any(|x| f.file_name().is_some_and(|n| n.to_string_lossy() == *x)));
    spec.exclude = exclude;
    Ok(Some(spec))
}

fn run_test(root: &Path, src: &Path, opt: &str, keep: bool) -> Outcome {
    let stem = src.file_stem().unwrap().to_string_lossy().into_owned();
    let name = if opt == "-O2" { stem.clone() } else { format!("{stem}{}", opt.replace('-', "_")) };
    let dir = root.join("target/cobalt-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let fail = |d: String| Outcome { name: name.clone(), ok: false, detail: d };
    let spec = match spec_of(src) {
        Ok(Some(s)) => s,
        Ok(None) => return Outcome { name: format!("{name} (skipped: run tests/programs/fetch.sh)"), ok: true, detail: String::new() },
        Err(e) => return fail(e),
    };
    let cxx = spec.cxx;

    // native
    let bin = dir.join(format!("{name}.native"));
    let cc = if cxx { "clang++" } else { "clang" };
    let mut native = Command::new(cc);
    native.args(["-O2", "-w", "-o"]).arg(&bin).args(&spec.inputs).args(&spec.flags).args(&spec.native_flags).arg("-lm");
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
    build.arg("build").args(&spec.cobalt_inputs).args(&spec.flags).arg("-o").arg(&out).arg("-w").arg(opt);
    for x in &spec.exclude {
        build.arg("--exclude").arg(x);
    }
    if spec.posix {
        build.arg("--posix");
    }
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

const BENCHES: &[(&str, u32)] =
    &[("sieve", 2_000_000), ("nbody", 100_000), ("sha_mix", 2_000_000), ("xorshift64", 1_000_000), ("sort", 200_000), ("sort_cpp", 200_000)];

/// Whole programs (tests/programs/*.test) timed natively and in Luau.
const PROGRAM_BENCHES: &[&str] = &["lua", "sqlite", "quickjs"];

fn bench_programs(root: &Path, filters: &[&String]) {
    let dir = root.join("target/cobalt-bench");
    for name in PROGRAM_BENCHES {
        if !filters.is_empty() && !filters.iter().any(|f| name.contains(f.as_str())) {
            continue;
        }
        let spec = match spec_of(&root.join(format!("tests/programs/{name}.test"))) {
            Ok(Some(s)) => s,
            Ok(None) => {
                println!("{name:<12} skipped (run tests/programs/fetch.sh)");
                continue;
            }
            Err(e) => {
                println!("{name:<12} {e}");
                continue;
            }
        };
        let bin = dir.join(format!("{name}.native"));
        let cc = if spec.cxx { "clang++" } else { "clang" };
        if let Err(e) = sh(Command::new(cc).args(["-O2", "-w", "-o"]).arg(&bin).args(&spec.inputs).args(&spec.flags).args(&spec.native_flags).arg("-lm")) {
            println!("{name:<12} native build failed: {e}");
            continue;
        }
        // best of 3 runs for both
        let mut native = f64::MAX;
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let _ = Command::new(&bin).output();
            native = native.min(t.elapsed().as_secs_f64());
        }
        let module = dir.join(format!("{name}.luau"));
        let mut build = Command::new(root.join("target/debug/cobalt"));
        build.arg("build").args(&spec.cobalt_inputs).args(&spec.flags).arg("-O2").arg("-w").arg("-o").arg(&module);
        for x in &spec.exclude {
            build.arg("--exclude").arg(x);
        }
        if let Err(e) = sh(&mut build) {
            println!("{name:<12} cobalt build failed: {e}");
            continue;
        }
        // a large program is a folder (init.luau + chunks): time it through require
        let module = if module.is_file() { module } else { module.with_extension("") };
        let runner = dir.join(format!("{name}.bench.luau"));
        std::fs::write(
            &runner,
            format!("local stdio = require(\"@lune/stdio\")\nlocal M = require(\"./{name}\")\nlocal t = os.clock()\nM.main()\nstdio.ewrite(string.format(\"cobalt=%.4fs\\n\", os.clock() - t))\n"),
        )
        .unwrap();
        let mut luau = f64::MAX;
        for _ in 0..3 {
            let o = Command::new(lune()).arg("run").arg(&runner).current_dir(root).output();
            if let Ok(o) = o {
                let err = String::from_utf8_lossy(&o.stderr);
                if let Some(v) = err.lines().rev().find_map(|l| l.strip_prefix("cobalt=")).and_then(|v| v.trim_end_matches('s').parse::<f64>().ok()) {
                    luau = luau.min(v);
                }
            }
        }
        let size: u64 = if module.is_dir() {
            std::fs::read_dir(&module).map(|r| r.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()).unwrap_or(0)
        } else {
            std::fs::metadata(&module).map(|m| m.len()).unwrap_or(0)
        };
        println!("{name:<12} native: {native:.4}s  luau: {luau:.4}s  ratio={:.1}x vs native C  module={} KB", luau / native, size / 1024);
    }
}

/// Benchmarks: each bench/<name>.c exports `bench(n)`; timed natively and in Luau, against a
/// handwritten Luau baseline.
fn bench(root: &Path, filters: &[&String]) {
    let dir = root.join("target/cobalt-bench");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, n) in BENCHES {
        if !filters.is_empty() && !filters.iter().any(|f| name.contains(f.as_str())) {
            continue;
        }
        let cxx = root.join(format!("bench/{name}.cpp")).exists();
        let src = root.join(format!("bench/{name}.{}", if cxx { "cpp" } else { "c" }));
        let main = dir.join(format!("{name}_main.c"));
        std::fs::write(
            &main,
            format!("#include <stdio.h>\n#include <time.h>\nunsigned bench(unsigned);\nint main(void) {{ clock_t t = clock(); unsigned r = bench({n}); printf(\"%u %.4fs\", r, (double)(clock() - t) / CLOCKS_PER_SEC); return 0; }}\n"),
        )
        .unwrap();
        let bin = dir.join(name);
        // natively, only cobalt.h comes from the sysroot (for COBALT_EXPORT)
        let inc = dir.join("include");
        std::fs::create_dir_all(&inc).unwrap();
        std::fs::copy(root.join("sysroot/include/cobalt.h"), inc.join("cobalt.h")).unwrap();
        let native = sh(Command::new(if cxx { "clang++" } else { "clang" })
            .args(["-O2", "-w", "-I"])
            .arg(&inc)
            .arg("-o")
            .arg(&bin)
            .arg(&src)
            .args(if cxx { vec!["-x", "c"] } else { vec![] })
            .arg(&main)
            .arg("-lm"))
            .and_then(|_| sh(&mut Command::new(&bin)))
            .map(|r| r.0)
            .unwrap_or_else(|e| e);
        let module = dir.join(format!("{name}.luau"));
        let built = Command::new(root.join("target/debug/cobalt")).arg("build").arg(&src).arg("-o").arg(&module).arg("-O2").output();
        match built {
            Ok(o) if o.status.success() => {}
            Ok(o) => {
                println!("{name}: build failed\n{}", String::from_utf8_lossy(&o.stderr));
                continue;
            }
            Err(e) => {
                println!("{name}: {e}");
                continue;
            }
        }
        let mut cmd = Command::new(lune());
        cmd.arg("run").arg(root.join("bench/runner.luau")).arg(&module).arg(n.to_string());
        let baseline = root.join(format!("bench/baseline/{name}.luau"));
        if baseline.exists() {
            cmd.arg(&baseline);
        }
        let out = sh(cmd.current_dir(root)).map(|r| r.0).unwrap_or_else(|e| e);
        println!("{name:<12} native: {}  luau: {}", native.trim(), out.trim());
    }
}

/// The clang-compatible drivers under real build systems: tests/programs/multi with make and
/// CMake (when installed), compared with the native build of the same program.
fn build_system_tests(root: &Path, filters: &[&String]) -> Vec<Outcome> {
    let mut out = vec![];
    let src = root.join("tests/programs/multi");
    let native_bin = root.join("target/cobalt-tests/multi.native");
    for (name, tool) in [("multi_make", "make"), ("multi_cmake", "cmake")] {
        if !filters.is_empty() && !filters.iter().any(|f| name.contains(f.as_str())) {
            continue;
        }
        if Command::new(tool).arg("--version").output().is_err() {
            out.push(Outcome { name: format!("{name} (skipped: no {tool})"), ok: true, detail: String::new() });
            continue;
        }
        let dir = root.join("target/cobalt-tests").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        let r = (|| -> Result<(String, String), String> {
            sh(Command::new("cp").arg("-r").arg(&src).arg(&dir))?;
            let cc = root.join("target/debug/cobalt-cc");
            let module = if tool == "make" {
                sh(Command::new("make").arg(format!("CC={}", cc.display())).current_dir(&dir))?;
                "app"
            } else {
                sh(Command::new("cmake").args(["-S", ".", "-B", "build"]).arg(format!("-DCMAKE_C_COMPILER={}", cc.display())).current_dir(&dir))?;
                sh(Command::new("cmake").args(["--build", "build"]).current_dir(&dir))?;
                "build/app"
            };
            std::fs::write(dir.join("run.luau"), format!("local M = require(\"./{module}\")\nM.main()\n")).unwrap();
            let got = sh(Command::new(lune()).arg("run").arg("run.luau").current_dir(&dir))?.0;
            let expected = sh(&mut Command::new(&native_bin))?.0;
            Ok((got, expected))
        })();
        out.push(match r {
            Ok((g, e)) if g == e => Outcome { name: name.into(), ok: true, detail: String::new() },
            Ok((g, e)) => Outcome { name: name.into(), ok: false, detail: format!("expected:\n{e}\ngot:\n{g}") },
            Err(e) => Outcome { name: name.into(), ok: false, detail: e },
        });
    }
    out
}

/// Load groups: tests/programs/lazy, split into small chunks with extra.c linked `--lazy=`,
/// against its expected.txt.
fn lazy_test(root: &Path) -> Outcome {
    let name = "lazy".to_string();
    let dir = root.join("target/cobalt-tests/lazy");
    let _ = std::fs::remove_dir_all(&dir);
    let r = (|| -> Result<String, String> {
        sh(Command::new("cp").arg("-r").arg(root.join("tests/programs/lazy")).arg(&dir))?;
        let cc = root.join("target/debug/cobalt-cc");
        for f in ["main", "extra"] {
            sh(Command::new(&cc).args(["--posix", "-c", &format!("{f}.c"), "-o", &format!("{f}.o")]).current_dir(&dir))?;
        }
        sh(Command::new(&cc).args(["--posix", "main.o", "--lazy=extra.o", "-o", "app.luau"]).env("LUAU_NATIVE_BUDGET", "2000").current_dir(&dir))?;
        if !dir.join("app/init.luau").exists() {
            return Err("the program was not split".into());
        }
        Ok(sh(Command::new(lune()).arg("run").arg("run.luau").current_dir(&dir))?.0)
    })();
    let expected = std::fs::read_to_string(root.join("tests/programs/lazy/expected.txt")).unwrap_or_default();
    match r {
        Ok(g) if g == expected => Outcome { name, ok: true, detail: String::new() },
        Ok(g) => Outcome { name, ok: false, detail: format!("expected:\n{expected}\ngot:\n{g}") },
        Err(e) => Outcome { name, ok: false, detail: e },
    }
}

/// Profile-guided native code: tests/programs/lazy linked with `--profile-generate` runs as
/// before and dumps a profile naming its functions (the load group's under its name); linked
/// again with `--native-profile`, it runs the same with fewer functions `@native`.
fn profile_test(root: &Path) -> Outcome {
    let name = "profile".to_string();
    let dir = root.join("target/cobalt-tests/profile");
    let _ = std::fs::remove_dir_all(&dir);
    let r = (|| -> Result<(), String> {
        sh(Command::new("cp").arg("-r").arg(root.join("tests/programs/lazy")).arg(&dir))?;
        let expected = std::fs::read_to_string(dir.join("expected.txt")).unwrap_or_default();
        let cc = root.join("target/debug/cobalt-cc");
        for f in ["main", "extra"] {
            sh(Command::new(&cc).args(["--posix", "-c", &format!("{f}.c"), "-o", &format!("{f}.o")]).current_dir(&dir))?;
        }
        let link = |extra: &str| sh(Command::new(&cc).args(["--posix", "main.o", "--lazy=extra.o", "-o", "app.luau", extra]).env("LUAU_NATIVE_BUDGET", "2000").current_dir(&dir));
        let native = || -> usize {
            let files = std::fs::read_dir(dir.join("app")).map(|d| d.flatten().map(|e| e.path()).collect::<Vec<_>>()).unwrap_or_default();
            files.iter().filter(|f| f.file_name().is_some_and(|n| n.to_string_lossy().starts_with("chunk"))).map(|f| std::fs::read_to_string(f).unwrap_or_default().matches("@native function").count()).sum()
        };
        link("--profile-generate")?;
        let all = native();
        let run = std::fs::read_to_string(dir.join("run.luau")).unwrap_or_default();
        std::fs::write(dir.join("run_profile.luau"), format!("{run}require(\"@lune/fs\").writeFile(\"profile.txt\", _G.COBALT_PROFILE_DUMP())\n")).unwrap();
        let got = sh(Command::new(lune()).arg("run").arg("run_profile.luau").current_dir(&dir))?.0;
        if got != expected {
            return Err(format!("instrumented: expected:\n{expected}\ngot:\n{got}"));
        }
        let profile = std::fs::read_to_string(dir.join("profile.txt")).unwrap_or_default();
        if !profile.lines().any(|l| l.ends_with("@main.c")) || !profile.lines().any(|l| l.ends_with("@extra:extra.c")) {
            return Err(format!("profile without main.c's and extra.c's functions:\n{profile}"));
        }
        link("--native-profile=profile.txt")?;
        let hot = native();
        if hot == 0 || hot >= all {
            return Err(format!("{hot} functions native with the profile, {all} without"));
        }
        let got = sh(Command::new(lune()).arg("run").arg("run.luau").current_dir(&dir))?.0;
        if got != expected {
            return Err(format!("with the profile: expected:\n{expected}\ngot:\n{got}"));
        }
        Ok(())
    })();
    match r {
        Ok(()) => Outcome { name, ok: true, detail: String::new() },
        Err(e) => Outcome { name, ok: false, detail: e },
    }
}

/// A bundle (`cobalt ld -r` with an archive, `cobalt objcopy -G`) keeps using its own copy
/// of a library that the rest of the program defines too.
fn bundle_test(root: &Path) -> Outcome {
    let name = "bundle".to_string();
    let dir = root.join("target/cobalt-tests/bundle");
    let _ = std::fs::remove_dir_all(&dir);
    let r = (|| -> Result<String, String> {
        sh(Command::new("cp").arg("-r").arg(root.join("tests/programs/bundle")).arg(&dir))?;
        let cc = root.join("target/debug/cobalt-cc");
        let cobalt = root.join("target/debug/cobalt");
        for f in ["main", "inner", "lib"] {
            sh(Command::new(&cc).args(["-c", &format!("{f}.c"), "-o", &format!("{f}.o")]).current_dir(&dir))?;
        }
        sh(Command::new("llvm-ar").args(["rcs", "libone.a", "lib.o"]).current_dir(&dir))?;
        sh(Command::new(&cobalt).args(["ld", "-r", "-o", "inner.bundle.o", "inner.o", "libone.a"]).current_dir(&dir))?;
        sh(Command::new(&cobalt).args(["objcopy", "-G", "inner_entry", "inner.bundle.o"]).current_dir(&dir))?;
        sh(Command::new(&cc).args(["main.o", "inner.bundle.o", "-o", "app.luau"]).current_dir(&dir))?;
        std::fs::write(dir.join("run.luau"), "local M = require(\"./app\")\nM.main()\n").unwrap();
        Ok(sh(Command::new(lune()).arg("run").arg("run.luau").current_dir(&dir))?.0)
    })();
    let expected = std::fs::read_to_string(root.join("tests/programs/bundle/expected.txt")).unwrap_or_default();
    match r {
        Ok(g) if g == expected => Outcome { name, ok: true, detail: String::new() },
        Ok(g) => Outcome { name, ok: false, detail: format!("expected:\n{expected}\ngot:\n{g}") },
        Err(e) => Outcome { name, ok: false, detail: e },
    }
}

/// A bundle's hidden thread-local is in the thread-local image (--posix, threads): the link
/// says nothing about one outside it, and each thread has its own copy.
fn bundle_tls_test(root: &Path) -> Outcome {
    let name = "bundle_tls".to_string();
    let dir = root.join("target/cobalt-tests/bundle_tls");
    let _ = std::fs::remove_dir_all(&dir);
    let r = (|| -> Result<String, String> {
        sh(Command::new("cp").arg("-r").arg(root.join("tests/programs/bundle_tls")).arg(&dir))?;
        let cc = root.join("target/debug/cobalt-cc");
        let cobalt = root.join("target/debug/cobalt");
        for f in ["main", "inner"] {
            sh(Command::new(&cc).args(["--posix", "-c", &format!("{f}.c"), "-o", &format!("{f}.o")]).current_dir(&dir))?;
        }
        sh(Command::new(&cobalt).args(["ld", "-r", "-o", "inner.bundle.o", "inner.o"]).current_dir(&dir))?;
        sh(Command::new(&cobalt).args(["objcopy", "-G", "inner_entry", "inner.bundle.o"]).current_dir(&dir))?;
        let out = Command::new(&cc).args(["--posix", "main.o", "inner.bundle.o", "-o", "app.luau"]).current_dir(&dir).output().map_err(|e| e.to_string())?;
        let err = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() || err.contains("thread-local") {
            return Err(format!("link: {err}"));
        }
        std::fs::write(dir.join("run.luau"), "local M = require(\"./app\")\nM.main()\n").unwrap();
        Ok(sh(Command::new(lune()).arg("run").arg("run.luau").current_dir(&dir))?.0)
    })();
    let expected = std::fs::read_to_string(root.join("tests/programs/bundle_tls/expected.txt")).unwrap_or_default();
    match r {
        Ok(g) if g == expected => Outcome { name, ok: true, detail: String::new() },
        Ok(g) => Outcome { name, ok: false, detail: format!("expected:\n{expected}\ngot:\n{g}") },
        Err(e) => Outcome { name, ok: false, detail: e },
    }
}

/// The Roblox bindings under Lune's @lune/roblox, against tests/roblox/expected.txt.
fn roblox_test(root: &Path, opt: &str) -> Outcome {
    let name = if opt == "-O2" { "roblox".to_string() } else { format!("roblox{}", opt.replace('-', "_")) };
    let dir = root.join("target/cobalt-tests");
    let out = dir.join(format!("{name}.luau"));
    let built = Command::new(root.join("target/debug/cobalt"))
        .arg(root.join("tests/roblox/roblox_test.cpp"))
        .arg(opt)
        .arg("-o")
        .arg(&out)
        .output();
    match built {
        Ok(o) if o.status.success() => {}
        Ok(o) => return Outcome { name, ok: false, detail: String::from_utf8_lossy(&o.stderr).into_owned() },
        Err(e) => return Outcome { name, ok: false, detail: e.to_string() },
    }
    let got = Command::new(lune()).arg("run").arg(root.join("tests/roblox/runner.luau")).arg(&out).current_dir(root).output();
    let got = match got {
        Ok(o) => String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr),
        Err(e) => return Outcome { name, ok: false, detail: e.to_string() },
    };
    let expected = std::fs::read_to_string(root.join("tests/roblox/expected.txt")).unwrap_or_default();
    if got == expected {
        Outcome { name, ok: true, detail: String::new() }
    } else {
        Outcome { name, ok: false, detail: format!("expected:\n{expected}\ngot:\n{got}") }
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
    let st = Command::new("cargo").args(["build", "-q", "-p", "cobalt", "--bins"]).current_dir(&root).status().unwrap();
    assert!(st.success(), "building cobalt failed");
    if args.iter().any(|a| a == "--bench") {
        bench(&root, &filters);
        bench_programs(&root, &filters);
        return;
    }
    let mut tests: Vec<PathBuf> = vec![];
    for dir in ["tests/c", "tests/cpp", "tests/posix", "tests/programs"] {
        if let Ok(rd) = std::fs::read_dir(root.join(dir)) {
            for e in rd.flatten() {
                let p = e.path();
                let ok = match p.extension().and_then(|e| e.to_str()) {
                    Some("c" | "cpp") => dir != "tests/programs",
                    Some("test") => true,
                    _ => false,
                };
                if ok {
                    tests.push(p);
                }
            }
        }
    }
    tests.sort();
    tests.retain(|t| filters.is_empty() || filters.iter().any(|f| t.file_name().unwrap().to_string_lossy().contains(f.as_str())));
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
    let mut results = results.into_inner().unwrap();
    if filters.is_empty() || filters.iter().any(|f| "roblox".contains(f.as_str())) {
        for o in &opts {
            let r = roblox_test(&root, o);
            println!("{} {}", if r.ok { "ok  " } else { "FAIL" }, r.name);
            results.push(r);
        }
    }
    // after the program tests: they built the native reference for multi
    if root.join("target/cobalt-tests/multi.native").exists() {
        for r in build_system_tests(&root, &filters) {
            println!("{} {}", if r.ok { "ok  " } else { "FAIL" }, r.name);
            results.push(r);
        }
    }
    if filters.is_empty() || filters.iter().any(|f| "lazy".contains(f.as_str())) {
        let r = lazy_test(&root);
        println!("{} {}", if r.ok { "ok  " } else { "FAIL" }, r.name);
        results.push(r);
    }
    if filters.is_empty() || filters.iter().any(|f| "profile".contains(f.as_str())) {
        let r = profile_test(&root);
        println!("{} {}", if r.ok { "ok  " } else { "FAIL" }, r.name);
        results.push(r);
    }
    if filters.is_empty() || filters.iter().any(|f| "bundle".contains(f.as_str())) {
        let r = bundle_test(&root);
        println!("{} {}", if r.ok { "ok  " } else { "FAIL" }, r.name);
        results.push(r);
    }
    if filters.is_empty() || filters.iter().any(|f| "bundle_tls".contains(f.as_str())) {
        let r = bundle_tls_test(&root);
        println!("{} {}", if r.ok { "ok  " } else { "FAIL" }, r.name);
        results.push(r);
    }
    let failed: Vec<&Outcome> = results.iter().filter(|r| !r.ok).collect();
    for f in &failed {
        println!("\n--- {} ---\n{}", f.name, f.detail);
    }
    println!("\n{} passed, {} failed", results.len() - failed.len(), failed.len());
    std::process::exit(if failed.is_empty() { 0 } else { 1 });
}
