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
        let _ = std::fs::remove_dir_all(&dir);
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
        let _ = std::fs::remove_dir_all(&dir);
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
    let tmp = dir.with_extension("tmp");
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
pub fn compile_source(src: &Path, out_ll: &Path, opt: &str, extra: &[String], verbose: bool) -> Result<(), String> {
    let cxx = is_cxx(src);
    if cxx {
        setup(verbose)?;
    }
    let mut cmd = Command::new(clang(cxx));
    cmd.args(target_flags(cxx)).args(opt_flags(opt)).args(extra).arg("-S").arg("-emit-llvm").arg("-o").arg(out_ll).arg(src);
    run(&mut cmd, verbose)
}

/// Read every input as LLVM IR text (compiling sources first).
pub fn load_inputs(opts: &BuildOpts, tmp: &Path) -> Result<Vec<(String, String)>, String> {
    // compile sources in parallel, keeping input order
    let jobs: Vec<(usize, &PathBuf)> = opts.inputs.iter().enumerate().collect();
    let results: Vec<std::sync::Mutex<Option<Result<Vec<(String, String)>, String>>>> =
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

fn load_one(opts: &BuildOpts, tmp: &Path, k: usize, input: &Path) -> Result<Vec<(String, String)>, String> {
    let ext = input.extension().and_then(|e| e.to_str()).unwrap_or("");
    match ext {
        "ll" | "o" => {
            let t = std::fs::read_to_string(input).map_err(|e| format!("{}: {e}", input.display()))?;
            Ok(vec![(input.display().to_string(), t)])
        }
        "a" => Ok(read_archive(input)?.into_iter().map(|(n, d)| (format!("{}({n})", input.display()), d)).collect()),
        e if SOURCE_EXTS.contains(&e) || e == "i" => {
            let stem = input.file_stem().unwrap().to_string_lossy();
            let ll = tmp.join(format!("{k}-{stem}.ll"));
            compile_source(input, &ll, &opts.opt, &opts.clang_args, opts.verbose)?;
            Ok(vec![(input.display().to_string(), std::fs::read_to_string(&ll).map_err(|e| e.to_string())?)])
        }
        _ => Err(format!("{}: unknown input type (expected C/C++ sources, .ll, .o, .a or folders)", input.display())),
    }
}

/// Members of a `.a` archive (System V / GNU format), as text.
pub fn read_archive(path: &Path) -> Result<Vec<(String, String)>, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !data.starts_with(b"!<arch>\n") {
        return Err(format!("{}: not an archive", path.display()));
    }
    let mut out = vec![];
    let mut i = 8;
    let mut longnames: Vec<u8> = vec![];
    while i + 60 <= data.len() {
        let hdr = &data[i..i + 60];
        let name = String::from_utf8_lossy(&hdr[0..16]).trim_end().to_string();
        let size: usize = String::from_utf8_lossy(&hdr[48..58]).trim().parse().map_err(|_| "bad archive member size")?;
        let body = &data[i + 60..(i + 60 + size).min(data.len())];
        i += 60 + size + (size & 1);
        if name == "/" || name == "/SYM64/" || name == "__.SYMDEF" {
            continue;
        }
        if name == "//" {
            longnames = body.to_vec();
            continue;
        }
        let name = if let Some(off) = name.strip_prefix('/').and_then(|n| n.parse::<usize>().ok()) {
            let rest = &longnames[off.min(longnames.len())..];
            let end = rest.iter().position(|&c| c == b'\n').unwrap_or(rest.len());
            String::from_utf8_lossy(&rest[..end]).trim_end_matches('/').to_string()
        } else {
            name.trim_end_matches('/').to_string()
        };
        let text = String::from_utf8(body.to_vec()).map_err(|_| format!("{}({name}): not a Cobalt object", path.display()))?;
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
    let mut texts = load_inputs(opts, tmp)?;
    let user_modules = texts.len();
    if !opts.nostdlib {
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
pub fn cc_main(args: &[String], cxx: bool) -> i32 {
    let mut compile_only = false;
    let mut out: Option<PathBuf> = None;
    let mut inputs = vec![];
    let mut flags = vec![];
    let mut opt = "-O2".to_string();
    let mut preprocess = false;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-c" => compile_only = true,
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
            s if s.starts_with("-l") || s.starts_with("-L") || s.starts_with("-Wl,") || s == "-pthread" || s == "-shared" || s == "-static" || s == "-rdynamic" => {}
            s if s.starts_with('-') => flags.push(s.to_string()),
            s => inputs.push(PathBuf::from(s)),
        }
        i += 1;
    }
    let verbose = std::env::var("COBALT_VERBOSE").is_ok();
    if preprocess || (inputs.is_empty() && !flags.is_empty()) {
        let mut cmd = Command::new(clang(cxx));
        cmd.args(target_flags(cxx)).args(&flags).args(&inputs);
        if let Some(o) = &out {
            cmd.arg("-o").arg(o);
        }
        let st = cmd.status().map(|s| s.code().unwrap_or(1)).unwrap_or(1);
        return st;
    }
    if compile_only {
        for src in &inputs {
            let o = match (&out, inputs.len()) {
                (Some(o), 1) => o.clone(),
                _ => PathBuf::from(src.file_name().unwrap()).with_extension("o"),
            };
            let mut cmd = Command::new(clang(cxx || is_cxx(src)));
            cmd.args(target_flags(cxx || is_cxx(src))).args(opt_flags(&opt)).args(&flags).arg("-S").arg("-emit-llvm").arg("-o").arg(&o).arg(src);
            if let Err(e) = run(&mut cmd, verbose) {
                eprintln!("{e}");
                return 1;
            }
        }
        return 0;
    }
    let opts = BuildOpts {
        inputs,
        out: Some(out.unwrap_or_else(|| PathBuf::from("a.luau"))),
        opt,
        clang_args: flags,
        minify: None,
        keep_ll: false,
        verbose,
        stack_size: 1 << 20,
        nostdlib: false,
        stdout: false,
        exclude: vec![],
    };
    match build(&opts) {
        Ok(_) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}
