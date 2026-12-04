//! Running clang, and the compile/link pipeline.

use std::path::{Path, PathBuf};
use std::process::Command;

pub struct BuildOpts {
    pub inputs: Vec<PathBuf>,
    pub out: Option<PathBuf>,
    pub opt: String,
    pub clang_args: Vec<String>,
    pub minify: Option<bool>,
    pub keep_ll: bool,
    pub verbose: bool,
    pub stack_size: u32,
    pub nostdlib: bool,
    /// Write the Luau to stdout instead of a file.
    pub stdout: bool,
    /// File or folder names to leave out when expanding folders.
    pub exclude: Vec<String>,
    /// Link musl and Cobalt's POSIX kernel instead of the small C library.
    pub posix: bool,
}

impl Default for BuildOpts {
    fn default() -> Self {
        BuildOpts {
            inputs: vec![],
            out: None,
            opt: "-O2".into(),
            clang_args: vec![],
            minify: None,
            keep_ll: false,
            verbose: false,
            stack_size: 1 << 20,
            nostdlib: false,
            stdout: false,
            exclude: vec![],
            posix: std::env::var("COBALT_POSIX").is_ok_and(|v| v == "1"),
        }
    }
}

const SOURCE_EXTS: &[&str] = &["c", "cc", "cpp", "cxx", "c++", "C"];
const HEADER_EXTS: &[&str] = &["h", "hh", "hpp", "hxx", "inc", "inl"];
/// Folders that never hold the program's sources.
const SKIP_DIRS: &[&str] = &[".git", ".hg", ".svn", "target", "build", "out", "node_modules", "CMakeFiles", ".cache"];

/// Replace folder inputs with the C/C++ sources inside them (recursively), and add every
/// folder that holds headers to the include path.
pub fn expand_inputs(opts: &mut BuildOpts) -> Result<(), String> {
    let mut files = vec![];
    let mut includes: Vec<PathBuf> = vec![];
    for input in std::mem::take(&mut opts.inputs) {
        if !input.is_dir() {
            if !input.exists() {
                return Err(format!("{}: no such file or folder", input.display()));
            }
            files.push(input);
            continue;
        }
        let mut found = vec![];
        let mut stack = vec![input.clone()];
        includes.push(input.clone());
        while let Some(dir) = stack.pop() {
            let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
                .map_err(|e| format!("{}: {e}", dir.display()))?
                .flatten()
                .map(|e| e.path())
                .collect();
            entries.sort();
            let mut has_headers = false;
            for p in entries {
                let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                if opts.exclude.iter().any(|x| *x == name) || name.starts_with('.') {
                    continue;
                }
                if p.is_dir() {
                    if !SKIP_DIRS.contains(&name.as_str()) {
                        stack.push(p);
                    }
                    continue;
                }
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
                if SOURCE_EXTS.contains(&ext) {
                    found.push(p);
                } else if HEADER_EXTS.contains(&ext) {
                    has_headers = true;
                }
            }
            if has_headers && !includes.contains(&dir) {
                includes.push(dir);
            }
        }
        if found.is_empty() {
            return Err(format!("{}: no C or C++ sources in this folder", input.display()));
        }
        found.sort();
        files.extend(found);
    }
    for inc in includes {
        opts.clang_args.push(format!("-I{}", inc.display()));
    }
    opts.inputs = files;
    Ok(())
}

fn cache_dir() -> PathBuf {
    if let Ok(d) = std::env::var("COBALT_CACHE") {
        return PathBuf::from(d);
    }
    if let Ok(d) = std::env::var("XDG_CACHE_HOME") {
        return PathBuf::from(d).join("cobalt");
    }
    if let Ok(h) = std::env::var("HOME") {
        return PathBuf::from(h).join(".cache/cobalt");
    }
    std::env::temp_dir().join("cobalt-cache")
}

/// The C library and the C++ ABI runtime, compiled once per version of their sources and
/// cached as LLVM IR.
pub fn libc_modules(verbose: bool, cxx: bool) -> Result<Vec<(String, String)>, String> {
    let mut out = runtime_modules("libc", verbose)?;
    out.extend(runtime_modules("cxxrt", verbose)?);
    if cxx {
        out.extend(libcxx_modules(verbose)?);
    }
    Ok(out)
}

/// The compiled parts of libc++, cached like the C library.
fn libcxx_modules(verbose: bool) -> Result<Vec<(String, String)>, String> {
    use std::hash::{Hash, Hasher};
    setup(verbose)?;
    let llvm = llvm_dir();
    let src = llvm.join("libcxx/src");
    let mut h = std::collections::hash_map::DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut h);
    LLVM_TAG.hash(&mut h);
    target_flags(true).hash(&mut h);
    opt_flags("-O2").hash(&mut h);
    LIBCXX_SOURCES.hash(&mut h);
    LIBCXX_PATCHES.hash(&mut h);
    for f in ["libcxx-config/__config_site", "include/cxxabi.h", "include/unistd.h", "include/time.h"] {
        std::fs::read(sysroot().join(f)).unwrap_or_default().hash(&mut h);
    }
    let dir = cache_dir().join(format!("libcxx-{:016x}", h.finish()));
    if !dir.join("done").exists() {
        let tmp = dir.with_extension(format!("tmp{}", std::process::id()));
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        for name in LIBCXX_SOURCES {
            let mut cmd = Command::new(clang(true));
            cmd.args(target_flags(true))
                .args(opt_flags("-O2"))
                .args(["-w", "-std=c++23", "-D_LIBCPP_BUILDING_LIBRARY", "-DLIBCXXRT", "-S", "-emit-llvm"])
                .arg("-I")
                .arg(&src)
                .arg("-I")
                .arg(src.join("include"))
                .arg("-I")
                .arg(llvm.join("libc"))
                .arg("-o")
                .arg(tmp.join(format!("{name}.ll")))
                .arg(src.join(format!("{name}.cpp")));
            run(&mut cmd, verbose).map_err(|e| format!("building libc++ ({name}.cpp): {e}"))?;
        }
        std::fs::write(tmp.join("done"), "").map_err(|e| e.to_string())?;
        // another build may have finished first: keep its copy (it may be in use)
        if !dir.join("done").exists() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        if std::fs::rename(&tmp, &dir).is_err() {
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }
    let mut out = vec![];
    for name in LIBCXX_SOURCES {
        let ll = dir.join(format!("{name}.ll"));
        out.push((format!("libc++/{name}.cpp"), std::fs::read_to_string(&ll).map_err(|e| format!("{}: {e}", ll.display()))?));
    }
    Ok(out)
}

fn runtime_modules(lib: &str, verbose: bool) -> Result<Vec<(String, String)>, String> {
    use std::hash::{Hash, Hasher};
    let sys = sysroot();
    let src_dir = sys.join(lib);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&src_dir)
        .map_err(|e| format!("{}: {e}", src_dir.display()))?
        .flatten()
        .map(|e| e.path())
        .collect();
    files.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut h);
    clang(false).hash(&mut h);
    target_flags(false).hash(&mut h);
    target_flags(true).hash(&mut h);
    opt_flags("-O2").hash(&mut h);
    for dir in [src_dir.clone(), sys.join("include"), sys.join("include/sys")] {
        let mut fs: Vec<PathBuf> = std::fs::read_dir(&dir).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        fs.sort();
        for f in fs {
            if f.is_file() {
                f.file_name().hash(&mut h);
                std::fs::read(&f).unwrap_or_default().hash(&mut h);
            }
        }
    }
    let dir = cache_dir().join(format!("{lib}-{:016x}", h.finish()));
    let sources: Vec<&PathBuf> = files.iter().filter(|f| f.extension().is_some_and(|e| e == "c" || e == "cpp")).collect();
    if !dir.join("done").exists() {
        let tmp = dir.with_extension(format!("tmp{}", std::process::id()));
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        for src in &sources {
            let ll = tmp.join(src.file_name().unwrap()).with_extension("ll");
            let cxx = is_cxx(src);
            let mut cmd = Command::new(clang(cxx));
            cmd.args(target_flags(cxx))
                .args(opt_flags("-O2"))
                .args(["-fno-builtin", "-w", "-S", "-emit-llvm"])
                .arg(if cxx { "-std=c++17" } else { "-std=gnu11" })
                .arg("-I")
                .arg(&src_dir)
                .arg("-o")
                .arg(&ll)
                .arg(src);
            run(&mut cmd, verbose).map_err(|e| format!("building the C library: {e}"))?;
        }
        std::fs::write(tmp.join("done"), "").map_err(|e| e.to_string())?;
        // another build may have finished first: keep its copy (it may be in use)
        if !dir.join("done").exists() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        if std::fs::rename(&tmp, &dir).is_err() {
            // another process got there first
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }
    let mut out = vec![];
    for src in &sources {
        let ll = dir.join(src.file_name().unwrap()).with_extension("ll");
        let t = std::fs::read_to_string(&ll).map_err(|e| format!("{}: {e}", ll.display()))?;
        out.push((format!("{lib}/{}", src.file_name().unwrap().to_string_lossy()), t));
    }
    Ok(out)
}

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/sysroot_files.rs"));
}

/// Directory holding Cobalt's headers (`include/`), C library and C++ runtime sources.
/// In a source checkout this is `sysroot/`; an installed binary extracts its embedded copy
/// into the cache once.
pub fn sysroot() -> PathBuf {
    if let Ok(p) = std::env::var("COBALT_SYSROOT") {
        return PathBuf::from(p);
    }
    let dev = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../sysroot"));
    if dev.join("include/cobalt.h").is_file() {
        return dev;
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (name, data) in embedded::SYSROOT {
        name.hash(&mut h);
        data.hash(&mut h);
    }
    let dir = cache_dir().join(format!("sysroot-{:016x}", h.finish()));
    if !dir.join(".complete").exists() {
        let tmp = dir.with_extension(format!("tmp{}", std::process::id()));
        for (name, data) in embedded::SYSROOT {
            let p = tmp.join(name);
            let _ = std::fs::create_dir_all(p.parent().unwrap());
            let _ = std::fs::write(&p, data);
        }
        let _ = std::fs::write(tmp.join(".complete"), "");
        if std::fs::rename(&tmp, &dir).is_err() {
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }
    dir
}

pub fn clang(cxx: bool) -> String {
    let var = if cxx { "COBALT_CLANGXX" } else { "COBALT_CLANG" };
    std::env::var(var).unwrap_or_else(|_| if cxx { "clang++".into() } else { "clang".into() })
}

fn is_cxx(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()), Some("cpp" | "cc" | "cxx" | "C" | "c++" | "mm"))
}

/// LLVM release whose libc++ Cobalt uses (fetched by `cobalt setup`).
pub const LLVM_TAG: &str = "llvmorg-21.1.0";

/// Where `cobalt setup` puts libc++: `<cache>/llvm-21.1.0`.
pub fn llvm_dir() -> PathBuf {
    cache_dir().join(format!("llvm-{}", LLVM_TAG.trim_start_matches("llvmorg-")))
}

/// libc++ sources that Cobalt compiles (the rest is header-only, or needs threads/files).
const LIBCXX_SOURCES: &[&str] = &[
    "algorithm", "any", "bind", "charconv", "chrono", "error_category", "exception", "expected", "functional", "hash",
    "memory", "optional", "random_shuffle", "stdexcept", "string", "system_error", "typeinfo", "variant", "vector",
    "verbose_abort", "valarray", "new_handler", "ios", "ios.instantiations", "iostream", "locale", "ostream", "strstream",
    "regex", "call_once",
];

/// Changes to libc++ for Cobalt: (file, original text, replacement).
const LIBCXX_PATCHES: &[(&str, &str, &str)] = &[
    // the branchless sort partitions with 64-bit bitsets, which Cobalt emulates with two numbers:
    // the classic partition is several times faster
    (
        "libcxx/include/__algorithm/sort.h",
        "inline const bool __use_branchless_sort =\n    __libcpp_is_contiguous_iterator",
        "inline const bool __use_branchless_sort =\n    false && __libcpp_is_contiguous_iterator",
    ),
];

fn apply_patches(dir: &Path) -> Result<(), String> {
    for (file, from, to) in LIBCXX_PATCHES {
        let p = dir.join(file);
        let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        if text.contains(to) {
            continue;
        }
        if !text.contains(from) {
            return Err(format!("{}: cannot apply Cobalt's patch (unexpected libc++ version?)", p.display()));
        }
        std::fs::write(&p, text.replacen(from, to, 1)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Fetch libc++ (headers and the sources Cobalt builds) into the cache.
pub fn setup(verbose: bool) -> Result<(), String> {
    let dir = llvm_dir();
    if dir.join("ready").exists() {
        return apply_patches(&dir);
    }
    eprintln!("cobalt: fetching libc++ ({LLVM_TAG}) into {}", dir.display());
    let tmp = dir.with_extension(format!("tmp{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.parent().unwrap()).map_err(|e| e.to_string())?;
    let git = |args: &[&str], cwd: &Path| -> Result<(), String> {
        let mut cmd = Command::new("git");
        cmd.args(args).current_dir(cwd);
        run(&mut cmd, verbose).map_err(|e| format!("git {}: {e}", args.join(" ")))
    };
    let parent = tmp.parent().unwrap().to_path_buf();
    git(
        &["clone", "-q", "--depth", "1", "--filter=blob:none", "--sparse", "--branch", LLVM_TAG, "https://github.com/llvm/llvm-project.git", tmp.to_str().unwrap()],
        &parent,
    )?;
    git(
        &[
            "sparse-checkout", "set", "libcxx/include", "libcxx/src", "libcxx/vendor", "libc/shared", "libc/src/__support", "libc/hdr",
            "libc/include/llvm-libc-macros", "libc/include/llvm-libc-types",
        ],
        &tmp,
    )?;
    // the generated assertion handler (__config_site comes from the sysroot)
    let overlay = tmp.join("overlay");
    std::fs::create_dir_all(&overlay).map_err(|e| e.to_string())?;
    std::fs::copy(tmp.join("libcxx/vendor/llvm/default_assertion_handler.in"), overlay.join("__assertion_handler")).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(tmp.join(".git"));
    apply_patches(&tmp)?;
    std::fs::write(tmp.join("ready"), LLVM_TAG).map_err(|e| e.to_string())?;
    if dir.join("ready").exists() {
        // set up by another build meanwhile
        let _ = std::fs::remove_dir_all(&tmp);
        return Ok(());
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&tmp, &dir).map_err(|e| e.to_string())?;
    Ok(())
}

/// The clang flags that target Cobalt.
/// The optimization flag plus Cobalt's tuning for it.
pub fn opt_flags(opt: &str) -> Vec<String> {
    let mut f = vec![opt.to_string()];
    // Full unrolling of constant-trip loops (LLVM's threshold is 150 at -O2, 300 at -O3): in Luau
    // loop overhead and buffer loads/stores cost far more than in native code, and unrolling a
    // loop that indexes a local array lets SROA turn the array into locals. Not for -Os/-Oz: the
    // flag would override their size thresholds too.
    if matches!(opt, "-O2" | "-O3" | "-O4" | "-Ofast") {
        f.extend(["-mllvm".to_string(), "-unroll-threshold=600".to_string()]);
    }
    f
}

pub fn target_flags(cxx: bool) -> Vec<String> {
    let sys = sysroot();
    let mut f: Vec<String> = [
        "--target=wasm32-unknown-unknown",
        "-mcpu=mvp",
        "-fno-vectorize",
        "-fno-slp-vectorize",
        "-nostdlibinc",
        "-U__wasm__",
        "-U__wasm32__",
        "-U__wasm",
        "-D__COBALT__=1",
        "-fno-stack-protector",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if cxx {
        // libc++ first: its C headers wrap the C library's
        let llvm = llvm_dir();
        for d in [sys.join("libcxx-config"), llvm.join("overlay"), llvm.join("libcxx/include")] {
            f.push("-isystem".into());
            f.push(d.to_string_lossy().into_owned());
        }
    }
    f.push("-isystem".into());
    f.push(sys.join("include").to_string_lossy().into_owned());
    if cxx {
        f.extend(["-fno-threadsafe-statics", "-fexceptions", "-fcxx-exceptions", "-nostdinc++"].iter().map(|s| s.to_string()));
    }
    f
}

fn run(cmd: &mut Command, verbose: bool) -> Result<(), String> {
    if verbose {
        eprintln!("+ {cmd:?}");
    }
    let out = cmd.output().map_err(|e| format!("could not run {:?}: {e}", cmd.get_program()))?;
    if !out.status.success() {
        return Err(format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).trim_end().to_string());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.trim().is_empty() {
        eprint!("{err}");
    }
    Ok(())
}

/// Compile one source file to textual LLVM IR.
pub fn compile_source(src: &Path, out_ll: &Path, opt: &str, extra: &[String], verbose: bool, posix: bool) -> Result<(), String> {
    let cxx = is_cxx(src);
    if cxx && !posix {
        setup(verbose)?;
    }
    let flags = if posix { posix_flags(verbose)? } else { target_flags(cxx) };
    let mut cmd = Command::new(clang(cxx));
    cmd.args(flags).args(opt_flags(opt)).args(extra).arg("-S").arg("-emit-llvm").arg("-o").arg(out_ll).arg(src);
    run(&mut cmd, verbose)
}

/// Read every input as LLVM IR text (compiling sources first).
/// Each entry is (name, IR text, whether it is an archive member).
pub fn load_inputs(opts: &BuildOpts, tmp: &Path) -> Result<Vec<(String, String, bool)>, String> {
    // compile sources in parallel, keeping input order
    let jobs: Vec<(usize, &PathBuf)> = opts.inputs.iter().enumerate().collect();
    let results: Vec<std::sync::Mutex<Option<Result<Vec<(String, String, bool)>, String>>>> =
        jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(jobs.len().max(1));
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some((k, input)) = jobs.get(i) else { break };
                *results[i].lock().unwrap() = Some(load_one(opts, tmp, *k, input));
            });
        }
    });
    let mut texts = vec![];
    for r in results {
        texts.extend(r.into_inner().unwrap().unwrap()?);
    }
    Ok(texts)
}

fn load_one(opts: &BuildOpts, tmp: &Path, k: usize, input: &Path) -> Result<Vec<(String, String, bool)>, String> {
    let ext = input.extension().and_then(|e| e.to_str()).unwrap_or("");
    match ext {
        "ll" | "o" => {
            let t = std::fs::read_to_string(input).map_err(|e| format!("{}: {e}", input.display()))?;
            Ok(vec![(input.display().to_string(), t, false)])
        }
        "a" => Ok(read_archive(input)?
            .into_iter()
            .filter(|(n, _)| !n.starts_with("__.SYMDEF") && n != "/" && n != "//")
            .map(|(n, d)| (format!("{}({n})", input.display()), d, true))
            .collect()),
        e if SOURCE_EXTS.contains(&e) || e == "i" => {
            let stem = input.file_stem().unwrap().to_string_lossy();
            let ll = tmp.join(format!("{k}-{stem}.ll"));
            compile_source(input, &ll, &opts.opt, &opts.clang_args, opts.verbose, opts.posix)?;
            Ok(vec![(input.display().to_string(), std::fs::read_to_string(&ll).map_err(|e| e.to_string())?, false)])
        }
        _ => Err(format!("{}: unknown input type (expected C/C++ sources, .ll, .o, .a or folders)", input.display())),
    }
}

/// Members of a `.a` archive (System V / GNU format), as text.
pub fn read_archive(path: &Path) -> Result<Vec<(String, String)>, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // a thin archive names its members' files (relative to the archive) instead of holding them
    let thin = data.starts_with(b"!<thin>\n");
    if !thin && !data.starts_with(b"!<arch>\n") {
        return Err(format!("{}: not an archive", path.display()));
    }
    let mut out = vec![];
    let mut i = 8;
    let mut longnames: Vec<u8> = vec![];
    while i + 60 <= data.len() {
        let hdr = &data[i..i + 60];
        let name = String::from_utf8_lossy(&hdr[0..16]).trim_end().to_string();
        let size: usize = String::from_utf8_lossy(&hdr[48..58]).trim().parse().map_err(|_| "bad archive member size")?;
        let special = name == "/" || name == "/SYM64/" || name == "__.SYMDEF" || name == "//";
        // in a thin archive, only the symbol table and the name table are stored inline
        let stored = if thin && !special { 0 } else { size };
        let body = &data[i + 60..(i + 60 + stored).min(data.len())];
        i += 60 + stored + (stored & 1);
        if name == "//" {
            longnames = body.to_vec();
            continue;
        }
        if special {
            continue;
        }
        let name = if let Some(off) = name.strip_prefix('/').and_then(|n| n.parse::<usize>().ok()) {
            let rest = &longnames[off.min(longnames.len())..];
            let end = rest.iter().position(|&c| c == b'\n').unwrap_or(rest.len());
            String::from_utf8_lossy(&rest[..end]).trim_end_matches('/').to_string()
        } else {
            name.trim_end_matches('/').to_string()
        };
        let bytes = if thin {
            let file = path.parent().unwrap_or(Path::new(".")).join(&name);
            std::fs::read(&file).map_err(|e| format!("{}({name}): {e}", path.display()))?
        } else {
            body.to_vec()
        };
        let text = String::from_utf8(bytes).map_err(|_| format!("{}({name}): not a Cobalt object", path.display()))?;
        out.push((name, text));
    }
    Ok(out)
}

pub fn build(opts: &BuildOpts) -> Result<PathBuf, String> {
    let out = opts.out.clone().unwrap_or_else(|| {
        let stem = opts.inputs[0].file_stem().unwrap_or_default().to_string_lossy().into_owned();
        PathBuf::from("out").join(format!("{stem}.luau"))
    });
    let tmp = std::env::temp_dir().join(format!("cobalt-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let r = build_in(opts, &tmp);
    if opts.keep_ll && !opts.stdout {
        if let Ok(rd) = std::fs::read_dir(&tmp) {
            for e in rd.flatten() {
                let _ = std::fs::copy(e.path(), out.with_file_name(e.file_name()));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    let files = r?;
    if opts.stdout {
        use std::io::Write;
        std::io::stdout().write_all(files[0].1.as_bytes()).map_err(|e| e.to_string())?;
        return Ok(out);
    }
    if let Some(d) = out.parent() {
        if !d.as_os_str().is_empty() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
    }
    // a split program is a folder `<out without .luau>/` with init.luau and its chunks (a
    // ModuleScript with child modules under Rojo); remove the other form if a stale one exists
    let dir = out.with_extension("");
    if files.len() == 1 {
        if dir.join("init.luau").exists() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        std::fs::write(&out, &files[0].1).map_err(|e| format!("{}: {e}", out.display()))?;
        return Ok(out);
    }
    let _ = std::fs::remove_file(&out);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, src) in &files {
        let p = dir.join(format!("{name}.luau"));
        std::fs::write(&p, src).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    eprintln!("cobalt: large program: split into {} modules in {}/ (init.luau and its chunks)", files.len(), dir.display());
    Ok(dir)
}

fn build_in(opts: &BuildOpts, tmp: &Path) -> Result<Vec<(String, String)>, String> {
    let loaded = load_inputs(opts, tmp)?;
    // objects first; archive members are libraries, linked only when something needs them
    let (mut texts, archived): (Vec<_>, Vec<_>) = loaded.into_iter().partition(|(_, _, member)| !member);
    let user_modules = texts.len();
    texts.extend(archived);
    let mut texts: Vec<(String, String)> = texts.into_iter().map(|(n, t, _)| (n, t)).collect();
    if opts.posix && !opts.nostdlib {
        texts.extend(posix_modules(opts.verbose)?);
    } else if !opts.nostdlib {
        // libc++ when the program is C++ (it uses the std::__1 namespace)
        let cxx = texts.iter().any(|(_, t)| t.contains("_ZNSt3__1") || t.contains("_ZNKSt3__1") || t.contains("@_ZTVNSt3__1"));
        texts.extend(libc_modules(opts.verbose, cxx)?);
    }
    let mut mods = vec![];
    for (name, t) in &texts {
        mods.push(cobalt_ll::parse_module(t).map_err(|e| format!("{name}: {e}"))?);
    }
    link(mods, user_modules, opts)
}

/// Link parsed modules into Luau source.
pub fn link(mods: Vec<cobalt_ll::Module>, user_modules: usize, opts: &BuildOpts) -> Result<Vec<(String, String)>, String> {
    let copts = cobalt_codegen::Options { stack_size: opts.stack_size, export_main: true, library_from: user_modules };
    let mut program = cobalt_codegen::compile(mods, &copts)?;
    if program.exports.is_empty() {
        eprintln!("cobalt: warning: nothing is exported (define main, or mark functions with COBALT_EXPORT from <cobalt.h>)");
    }
    luau_lir::passes::optimize(&mut program);
    // large programs are split into several modules, unless they go to stdout
    let files = luau_lir::emit_program_files(&program, !opts.stdout)?;
    // optimized builds are minified unless asked not to
    let optimized = !matches!(opts.opt.as_str(), "-O0" | "-O1" | "-Og");
    Ok(files
        .into_iter()
        .map(|(name, src)| {
            let src = if opts.minify.unwrap_or(optimized) {
                luau_lir::minify::minify_with(&src, luau_lir::minify::Options { strip_local_types: false, alias_in_loops: true })
            } else {
                src
            };
            (name, src)
        })
        .collect())
}

/// Clang-compatible driver: `-c` writes a Cobalt object (LLVM IR text); otherwise links.
/// Split a response file's contents into arguments (whitespace-separated, with shell-style
/// quoting and backslash escapes, as GCC and clang read them).
fn split_response(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut have = false;
    let mut quote: Option<char> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('\''), c) => cur.push(c),
            (_, '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    have = true;
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                have = true;
            }
            (None, c) if c.is_whitespace() => {
                if have || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                have = false;
            }
            (None, c) => cur.push(c),
        }
    }
    if have || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Expand `@file` arguments (response files, used by build tools for long command lines).
fn expand_response_files(args: &[String]) -> Vec<String> {
    let mut out = vec![];
    for a in args {
        if let Some(path) = a.strip_prefix('@') {
            if let Ok(text) = std::fs::read_to_string(path) {
                out.extend(expand_response_files(&split_response(&text)));
                continue;
            }
        }
        out.push(a.clone());
    }
    out
}

pub fn cc_main(args: &[String], cxx: bool) -> i32 {
    let args = &expand_response_files(args)[..];
    let mut compile_only = false;
    let mut out: Option<PathBuf> = None;
    let mut inputs = vec![];
    let mut flags = vec![];
    let mut opt = "-O2".to_string();
    let mut preprocess = false;
    let mut posix = std::env::var("COBALT_POSIX").is_ok_and(|v| v == "1");
    let mut lib_dirs: Vec<PathBuf> = vec![];
    let mut libs: Vec<String> = vec![];
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-c" => compile_only = true,
            "--posix" | "-posix" => posix = true,
            "-E" | "-M" | "-MM" => {
                preprocess = true;
                flags.push(a.clone());
            }
            "-o" => {
                i += 1;
                out = args.get(i).map(PathBuf::from);
            }
            "-MF" | "-MT" | "-MQ" | "-include" | "-isystem" | "-I" | "-D" | "-U" | "-x" | "-idirafter" | "-iquote" => {
                flags.push(a.clone());
                i += 1;
                if let Some(v) = args.get(i) {
                    flags.push(v.clone());
                }
            }
            s if s.starts_with("-O") => opt = s.to_string(),
            // the linker's version, for build systems that probe it: Cobalt links like GNU ld
            "-Wl,--version" | "-Wl,-v" => {
                println!("GNU ld (Cobalt) 2.42");
                return 0;
            }
            "-L" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    lib_dirs.push(PathBuf::from(v));
                }
            }
            "-l" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    libs.push(v.clone());
                }
            }
            s if s.starts_with("-L") => lib_dirs.push(PathBuf::from(&s[2..])),
            s if s.starts_with("-l") => libs.push(s[2..].to_string()),
            s if s.starts_with("-Wl,") || s == "-pthread" || s == "-shared" || s == "-static" || s == "-rdynamic" || s == "-pie" || s == "-no-pie" => {}
            s if s.starts_with('-') => flags.push(s.to_string()),
            s => inputs.push(PathBuf::from(s)),
        }
        i += 1;
    }
    let verbose = std::env::var("COBALT_VERBOSE").is_ok();
    if preprocess || (inputs.is_empty() && !flags.is_empty()) {
        let mut cmd = Command::new(clang(cxx));
        cmd.args(if posix { match posix_flags(verbose) { Ok(f) => f, Err(e) => { eprintln!("{e}"); return 1; } } } else { target_flags(cxx) }).args(&flags).args(&inputs);
        if let Some(o) = &out {
            cmd.arg("-o").arg(o);
        }
        let st = cmd.status().map(|s| s.code().unwrap_or(1)).unwrap_or(1);
        return st;
    }
    if compile_only {
        let pflags = if posix {
            match posix_flags(verbose) {
                Ok(f) => Some(f),
                Err(e) => {
                    eprintln!("{e}");
                    return 1;
                }
            }
        } else {
            None
        };
        for src in &inputs {
            let o = match (&out, inputs.len()) {
                (Some(o), 1) => o.clone(),
                _ => PathBuf::from(src.file_name().unwrap()).with_extension("o"),
            };
            let mut cmd = Command::new(clang(cxx || is_cxx(src)));
            cmd.args(pflags.clone().unwrap_or_else(|| target_flags(cxx || is_cxx(src)))).args(opt_flags(&opt)).args(&flags).arg("-S").arg("-emit-llvm").arg("-o").arg(&o).arg(src);
            if let Err(e) = run(&mut cmd, verbose) {
                eprintln!("{e}");
                return 1;
            }
        }
        return 0;
    }
    // -lname: libname.a from the -L directories (system libraries are part of Cobalt's runtime)
    for l in &libs {
        if let Some(p) = lib_dirs.iter().map(|d| d.join(format!("lib{l}.a"))).find(|p| p.exists()) {
            inputs.push(p);
        } else if verbose {
            eprintln!("cobalt-cc: -l{l}: no lib{l}.a in the -L directories; assuming the runtime provides it");
        }
    }
    let opts = BuildOpts {
        inputs,
        out: Some(out.unwrap_or_else(|| PathBuf::from("a.luau"))),
        opt,
        clang_args: flags,
        // COBALT_MINIFY=0: readable output (for debugging builds made through cobalt-cc)
        minify: match std::env::var("COBALT_MINIFY").as_deref() {
            Ok("0") => Some(false),
            Ok("1") => Some(true),
            _ => None,
        },
        keep_ll: false,
        verbose,
        stack_size: 1 << 20,
        nostdlib: false,
        stdout: false,
        exclude: vec![],
        posix,
    };
    match build(&opts) {
        Ok(_) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

// ---------------------------------------------------------------- POSIX (musl)

pub const MUSL_VERSION: &str = "1.2.5";
const MUSL_SHA256: &str = "a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4";

/// Where `cobalt setup --posix` (or the first `--posix` build) puts musl's sources.
pub fn musl_dir() -> PathBuf {
    cache_dir().join(format!("musl-{MUSL_VERSION}"))
}

fn fetch_musl(verbose: bool) -> Result<(), String> {
    let dir = musl_dir();
    if dir.join("ready").exists() {
        return Ok(());
    }
    eprintln!("cobalt: fetching musl {MUSL_VERSION} into {}", dir.display());
    let tmp = dir.with_extension(format!("tmp{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let tarball = tmp.join("musl.tar.gz");
    run(Command::new("curl").args(["-fsSL", &format!("https://musl.libc.org/releases/musl-{MUSL_VERSION}.tar.gz"), "-o"]).arg(&tarball), verbose)?;
    let sum = Command::new("sha256sum").arg(&tarball).output().map_err(|e| format!("sha256sum: {e}"))?;
    let sum = String::from_utf8_lossy(&sum.stdout);
    if !sum.starts_with(MUSL_SHA256) {
        return Err(format!("musl download has the wrong checksum: {}", sum.trim()));
    }
    run(Command::new("tar").arg("-xzf").arg(&tarball).arg("-C").arg(&tmp).arg("--strip-components=1"), verbose)?;
    let _ = std::fs::remove_file(&tarball);
    std::fs::write(tmp.join("ready"), MUSL_VERSION).map_err(|e| e.to_string())?;
    if dir.join("ready").exists() {
        // fetched by another build meanwhile
        let _ = std::fs::remove_dir_all(&tmp);
        return Ok(());
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&tmp, &dir).map_err(|e| e.to_string())
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for e in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?.flatten() {
        let p = e.path();
        let dst = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &dst)?;
        } else if !p.extension().is_some_and(|x| x == "in") {
            std::fs::copy(&p, &dst).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn hash_dir(dir: &Path, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    let mut fs: Vec<PathBuf> = std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    fs.sort();
    for f in fs {
        if f.is_dir() {
            hash_dir(&f, h);
        } else {
            f.file_name().hash(h);
            std::fs::read(&f).unwrap_or_default().hash(h);
        }
    }
}

/// musl's generated headers and an installed include tree for `--posix` programs.
/// Returns the root: `<root>/include` (public) and `<root>/gen` (musl's build-time headers).
pub fn posix_root(verbose: bool) -> Result<PathBuf, String> {
    use std::hash::{Hash, Hasher};
    fetch_musl(verbose)?;
    let musl = musl_dir();
    let arch = sysroot().join("posix/arch/cobalt");
    let mut h = std::collections::hash_map::DefaultHasher::new();
    MUSL_VERSION.hash(&mut h);
    hash_dir(&arch, &mut h);
    std::fs::read(sysroot().join("include/cobalt.h")).unwrap_or_default().hash(&mut h);
    hash_dir(&sysroot().join("posix/include"), &mut h);
    let root = cache_dir().join(format!("posix-{:016x}", h.finish()));
    if root.join("done").exists() {
        return Ok(root);
    }
    let tmp = root.with_extension(format!("tmp{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let generated = tmp.join("gen");
    std::fs::create_dir_all(generated.join("include/bits")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(generated.join("src/internal")).map_err(|e| e.to_string())?;
    let alltypes = Command::new("sed")
        .arg("-f")
        .arg(musl.join("tools/mkalltypes.sed"))
        .arg(arch.join("bits/alltypes.h.in"))
        .arg(musl.join("include/alltypes.h.in"))
        .output()
        .map_err(|e| format!("sed: {e}"))?;
    std::fs::write(generated.join("include/bits/alltypes.h"), alltypes.stdout).map_err(|e| e.to_string())?;
    let sys_in = std::fs::read_to_string(arch.join("bits/syscall.h.in")).map_err(|e| e.to_string())?;
    let mut sys = sys_in.clone();
    for line in sys_in.lines() {
        if line.contains("__NR_") {
            sys.push_str(&line.replace("__NR_", "SYS_"));
            sys.push('\n');
        }
    }
    std::fs::write(generated.join("include/bits/syscall.h"), sys).map_err(|e| e.to_string())?;
    std::fs::write(generated.join("src/internal/version.h"), format!("#define VERSION \"{MUSL_VERSION}\"\n")).map_err(|e| e.to_string())?;
    // installed headers: musl's, then the generic and Cobalt arch bits, then the generated ones
    let inc = tmp.join("include");
    copy_dir(&musl.join("include"), &inc)?;
    copy_dir(&musl.join("arch/generic/bits"), &inc.join("bits"))?;
    copy_dir(&arch.join("bits"), &inc.join("bits"))?;
    copy_dir(&generated.join("include/bits"), &inc.join("bits"))?;
    std::fs::copy(sysroot().join("include/cobalt.h"), inc.join("cobalt.h")).map_err(|e| e.to_string())?;
    // Cobalt's own POSIX-mode headers (fibers)
    copy_dir(&sysroot().join("posix/include"), &inc)?;
    std::fs::write(tmp.join("done"), "").map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&root);
    if std::fs::rename(&tmp, &root).is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    Ok(root)
}

fn posix_base_flags() -> Vec<String> {
    [
        "--target=wasm32-unknown-unknown",
        "-mcpu=mvp",
        "-fno-vectorize",
        "-fno-slp-vectorize",
        "-U__wasm__",
        "-U__wasm32__",
        "-U__wasm",
        "-D__COBALT__=1",
        "-D__COBALT_POSIX__=1",
        "-fno-stack-protector",
        // long double is double (what Cobalt computes anyway), as musl's headers say
        "-Xclang",
        "-mlong-double-64",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Clang flags for user code in `--posix` builds: musl's headers instead of Cobalt's.
pub fn posix_flags(verbose: bool) -> Result<Vec<String>, String> {
    let root = posix_root(verbose)?;
    let mut f = posix_base_flags();
    // the system call interface is Linux's (musl), so programs see a Linux system
    for d in ["-D__linux__=1", "-D__linux=1", "-D__unix__=1", "-D__unix=1"] {
        f.push(d.into());
    }
    f.push("-nostdlibinc".into());
    f.push("-isystem".into());
    f.push(root.join("include").to_string_lossy().into_owned());
    Ok(f)
}

/// musl and the Cobalt kernel, compiled once and cached.
fn posix_modules(verbose: bool) -> Result<Vec<(String, String)>, String> {
    use std::hash::{Hash, Hasher};
    let root = posix_root(verbose)?;
    let musl = musl_dir();
    let arch = sysroot().join("posix/arch/cobalt");
    let kernel = sysroot().join("posix/kernel");
    // musl's portable sources (Cobalt has no per-architecture assembly), minus what Cobalt's
    // runtime provides (allocator, memcpy and friends) and what needs assembly
    const SKIP_DIRS: &[&str] = &["ldso", "malloc"];
    const SKIP_FILES: &[&str] = &[
        "string/memcpy.c", "string/memmove.c", "string/memset.c", "string/memcmp.c", "string/strlen.c",
        "thread/pthread_cancel.c", "thread/clone.c",
    ];
    let mut sources: Vec<(String, PathBuf)> = vec![];
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(musl.join("src")).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
    dirs.sort();
    for d in dirs {
        let dname = d.file_name().unwrap().to_string_lossy().into_owned();
        if !d.is_dir() || SKIP_DIRS.contains(&dname.as_str()) {
            continue;
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(&d).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
        files.sort();
        for f in files {
            let fname = f.file_name().unwrap().to_string_lossy().into_owned();
            if f.extension().is_some_and(|e| e == "c") && !SKIP_FILES.contains(&format!("{dname}/{fname}").as_str()) {
                sources.push((format!("musl/{dname}/{fname}"), f));
            }
        }
    }
    let mut kfiles: Vec<PathBuf> = std::fs::read_dir(&kernel).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    kfiles.sort();
    for f in kfiles {
        if f.extension().is_some_and(|e| e == "c") {
            sources.push((format!("kernel/{}", f.file_name().unwrap().to_string_lossy()), f));
        }
    }
    let mut flags = posix_base_flags();
    flags.extend(
        ["-std=c99", "-ffreestanding", "-nostdinc", "-D_XOPEN_SOURCE=700", "-fno-strict-aliasing", "-w", "-O2", "-S", "-emit-llvm"]
            .iter()
            .map(|s| s.to_string()),
    );
    flags.extend(opt_flags("-O2"));
    for inc in [arch.clone(), musl.join("arch/generic"), root.join("gen/src/internal"), musl.join("src/include"), musl.join("src/internal"), root.join("gen/include"), musl.join("include"), root.join("include")] {
        flags.push("-I".into());
        flags.push(inc.to_string_lossy().into_owned());
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut h);
    MUSL_VERSION.hash(&mut h);
    clang(false).hash(&mut h);
    flags.hash(&mut h);
    hash_dir(&arch, &mut h);
    hash_dir(&kernel, &mut h);
    let dir = cache_dir().join(format!("posix-lib-{:016x}", h.finish()));
    let out_name = |name: &str| name.replace('/', "__").replace(".c", ".ll");
    if !dir.join("done").exists() {
        let tmp = dir.with_extension(format!("tmp{}", std::process::id()));
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        eprintln!("cobalt: building musl and the POSIX kernel ({} files, once)", sources.len());
        let next = std::sync::atomic::AtomicUsize::new(0);
        let errors = std::sync::Mutex::new(vec![]);
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        std::thread::scope(|sc| {
            for _ in 0..threads {
                sc.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((name, src)) = sources.get(i) else { break };
                    let mut cmd = Command::new(clang(false));
                    cmd.args(&flags).arg("-o").arg(tmp.join(out_name(name))).arg(src);
                    if let Err(e) = run(&mut cmd, verbose) {
                        errors.lock().unwrap().push(format!("{name}: {e}"));
                    }
                });
            }
        });
        let errors = errors.into_inner().unwrap();
        if !errors.is_empty() {
            return Err(format!("building musl ({} failures):\n{}", errors.len(), errors.iter().take(10).cloned().collect::<Vec<_>>().join("\n")));
        }
        std::fs::write(tmp.join("done"), "").map_err(|e| e.to_string())?;
        // another build may have finished first: keep its copy (it may be in use)
        if !dir.join("done").exists() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        if std::fs::rename(&tmp, &dir).is_err() {
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }
    let mut out = vec![];
    for (name, _) in &sources {
        let ll = dir.join(out_name(name));
        out.push((name.clone(), std::fs::read_to_string(&ll).map_err(|e| format!("{}: {e}", ll.display()))?));
    }
    Ok(out)
}
