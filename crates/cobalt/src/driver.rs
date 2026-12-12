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
    /// Inputs whose code a split program loads only when it is first called (`--lazy=<file>`):
    /// one load group each, named after the file.
    pub lazy: Vec<PathBuf>,
    /// Inputs whose code takes part in stack unwinding (`--unwind=<file>`, for fork): when
    /// any are given, the rest (the C library, a kernel the program hosts) never unwinds.
    pub unwind: Vec<PathBuf>,
    /// The load groups' loops let the host have its turn now and then (`--preempt-lazy`:
    /// `luau_lir::passes::preempt`), for hosts with a script timeout.
    pub preempt_lazy: bool,
    /// Profile-guided native code (`--native-profile=<file>`): only the profile's hot
    /// functions are `@native`, the rest run in the interpreter (see `read_native_profile`).
    pub native_profile: Option<PathBuf>,
    /// The share of the profile's work whose functions are native (`--native-coverage=<pct>`,
    /// default all of it): the hottest functions first.
    pub native_coverage: f64,
    /// Megabytes of native code (estimated) for the profile's functions (`--native-budget=<MB>`):
    /// those that do the most work for their size first. Default: no limit.
    pub native_budget: Option<f64>,
    /// Count calls and loop iterations for a profile (`--profile-generate`, or
    /// `COBALT_PROFILE_GENERATE=1`): the program's `_G.COBALT_PROFILE_DUMP()` returns it.
    pub profile_generate: bool,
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
            lazy: vec![],
            unwind: vec![],
            preempt_lazy: false,
            native_profile: None,
            native_coverage: 100.0,
            native_budget: None,
            profile_generate: std::env::var("COBALT_PROFILE_GENERATE").is_ok_and(|v| v == "1"),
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
    libcxx_modules_for(verbose, false)
}

/// ... for Cobalt's C library, or for musl (POSIX mode)
fn libcxx_modules_for(verbose: bool, posix: bool) -> Result<Vec<(String, String)>, String> {
    use std::hash::{Hash, Hasher};
    setup(verbose)?;
    let flags = if posix { posix_flags_for(verbose, true)? } else { target_flags(true) };
    let llvm = llvm_dir();
    let src = llvm.join("libcxx/src");
    let mut h = std::collections::hash_map::DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut h);
    LLVM_TAG.hash(&mut h);
    flags.hash(&mut h);
    opt_flags("-O2").hash(&mut h);
    LIBCXX_SOURCES.hash(&mut h);
    LIBCXX_POSIX_SOURCES.hash(&mut h);
    LIBCXX_PATCHES.hash(&mut h);
    for f in ["libcxx-config/__config_site", "posix/libcxx-config/__config_site", "include/cxxabi.h", "include/unistd.h", "include/time.h"] {
        std::fs::read(sysroot().join(f)).unwrap_or_default().hash(&mut h);
    }
    let dir = cache_dir().join(format!("{}-{:016x}", if posix { "libcxx-posix" } else { "libcxx" }, h.finish()));
    if !dir.join("done").exists() {
        let tmp = dir.with_extension(format!("tmp{}", std::process::id()));
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        let names: Vec<&str> =
            LIBCXX_SOURCES.iter().chain(if posix { LIBCXX_POSIX_SOURCES } else { &[] }).copied().collect();
        for name in names {
            if let Some(d) = tmp.join(format!("{name}.ll")).parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            let mut cmd = Command::new(clang(true));
            cmd.args(&flags)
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
    for name in LIBCXX_SOURCES.iter().chain(if posix { LIBCXX_POSIX_SOURCES } else { &[] }) {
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

/// ... and in POSIX mode, which has threads and files, libc++'s threads and std::filesystem too.
const LIBCXX_POSIX_SOURCES: &[&str] = &[
    "atomic", "barrier", "condition_variable", "condition_variable_destructor", "mutex", "mutex_destructor",
    "shared_mutex", "thread", "filesystem/directory_entry", "filesystem/directory_iterator",
    "filesystem/filesystem_clock", "filesystem/filesystem_error", "filesystem/operations", "filesystem/path",
    "random", "future",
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
    let flags = if posix { posix_flags_for(verbose, cxx)? } else { target_flags(cxx) };
    let mut cmd = Command::new(clang(cxx));
    cmd.args(flags).args(opt_flags(opt)).args(extra).arg("-S").arg("-emit-llvm").arg("-o").arg(out_ll).arg(src);
    run(&mut cmd, verbose)
}

/// Read every input as LLVM IR text (compiling sources first).
/// Each entry is (name, IR text, whether it is an archive member).
/// A module to link, with the namespace it belongs to (see `cobalt_codegen::cx::LinkSpec`).
pub struct Input {
    pub name: String,
    pub text: String,
    /// An archive member: linked only when something needs it.
    pub library: bool,
    pub ns: u32,
    /// Load group (see `BuildOpts::lazy`): 0 for code loaded with the program.
    pub lazy: u32,
    /// Takes part in stack unwinding (see `BuildOpts::unwind`).
    pub unwind: bool,
}

/// Everything the inputs bring: modules, plus what bundles carry.
#[derive(Default)]
pub struct Loaded {
    pub inputs: Vec<Input>,
    pub scripts: Vec<(u32, String)>,
    pub exports: std::collections::HashMap<u32, std::collections::HashSet<String>>,
}

impl Loaded {
    fn append(&mut self, o: Loaded) {
        self.inputs.extend(o.inputs);
        self.scripts.extend(o.scripts);
        self.exports.extend(o.exports);
    }

    /// Add an object's text: LLVM IR, or a bundle (expanded, with its own namespace when it
    /// keeps symbols to itself). `next_ns` allocates namespace ids.
    fn add_object(&mut self, name: String, text: String, library: bool, ns: u32, next_ns: &mut u32) -> Result<(), String> {
        if !text.starts_with(BUNDLE_MAGIC) {
            self.inputs.push(Input { name, text, library, ns, lazy: 0, unwind: false });
            return Ok(());
        }
        let b = parse_bundle(&text).map_err(|e| format!("{name}: {e}"))?;
        self.add_bundle(&name, b, library, ns, next_ns);
        Ok(())
    }

    fn add_bundle(&mut self, name: &str, b: Bundle, library: bool, ns: u32, next_ns: &mut u32) {
        let ns = match b.exports {
            Some(e) => {
                *next_ns += 1;
                self.exports.insert(*next_ns, e.into_iter().collect());
                *next_ns
            }
            None => ns,
        };
        for sc in b.scripts {
            self.scripts.push((ns, sc));
        }
        for m in b.members {
            match m {
                BundleMember::Ir { name: n, text, library: lib } => {
                    self.inputs.push(Input { name: format!("{name}({n})"), text, library: library || lib, ns, lazy: 0, unwind: false })
                }
                // a bundle as a unit: always linked
                BundleMember::Bundle { name: n, bundle } => self.add_bundle(&format!("{name}({n})"), bundle, false, ns, next_ns),
            }
        }
    }
}

pub fn load_inputs(opts: &BuildOpts, tmp: &Path) -> Result<Loaded, String> {
    // compile sources in parallel, keeping input order
    let jobs: Vec<(usize, &PathBuf)> = opts.inputs.iter().enumerate().collect();
    let results: Vec<std::sync::Mutex<Option<Result<Loaded, String>>>> = jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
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
    let mut all = Loaded::default();
    for (r, (_, input)) in results.into_iter().zip(&jobs) {
        let mut l = r.into_inner().unwrap().unwrap()?;
        if let Some(g) = opts.lazy.iter().position(|p| p == *input) {
            for i in &mut l.inputs {
                i.lazy = g as u32 + 1;
            }
        }
        if opts.unwind.iter().any(|p| p == *input) {
            for i in &mut l.inputs {
                i.unwind = true;
            }
        }
        all.append(l);
    }
    Ok(all)
}

fn load_one(opts: &BuildOpts, tmp: &Path, k: usize, input: &Path) -> Result<Loaded, String> {
    let ext = input.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mut out = Loaded::default();
    // namespace ids of this input's bundles
    let mut next_ns = (k as u32 + 1) << 16;
    match ext {
        "a" => {
            for (n, d) in read_archive(input)? {
                if n.starts_with("__.SYMDEF") || n == "/" || n == "//" {
                    continue;
                }
                out.add_object(format!("{}({n})", input.display()), d, true, 0, &mut next_ns)?;
            }
        }
        e if SOURCE_EXTS.contains(&e) || e == "i" => {
            let stem = input.file_stem().unwrap().to_string_lossy();
            let ll = tmp.join(format!("{k}-{stem}.ll"));
            compile_source(input, &ll, &opts.opt, &opts.clang_args, opts.verbose, opts.posix)?;
            let t = std::fs::read_to_string(&ll).map_err(|e| e.to_string())?;
            out.add_object(input.display().to_string(), t, false, 0, &mut next_ns)?;
        }
        // objects (LLVM IR, or a bundle from `cobalt ld -r`), whatever their extension
        _ => {
            let t = std::fs::read_to_string(input).map_err(|e| format!("{}: {e}", input.display()))?;
            if !(ext == "ll" || ext == "o" || t.starts_with(BUNDLE_MAGIC) || t.starts_with("; ModuleID")) {
                return Err(format!("{}: unknown input type (expected C/C++ sources, .ll, .o, .a or folders)", input.display()));
            }
            out.add_object(input.display().to_string(), t, false, 0, &mut next_ns)?;
        }
    }
    Ok(out)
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
        // ("@name": not a module, beside the folder: `<out>.name`)
        let p = match name.strip_prefix('@') {
            Some(n) => dir.with_extension(n),
            None => dir.join(format!("{name}.luau")),
        };
        std::fs::write(&p, src).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    eprintln!("cobalt: large program: split into {} modules in {}/ (init.luau and its chunks)", files.len(), dir.display());
    Ok(dir)
}

fn build_in(opts: &BuildOpts, tmp: &Path) -> Result<Vec<(String, String)>, String> {
    let loaded = load_inputs(opts, tmp)?;
    // objects first; archive members are libraries, linked only when something needs them
    let (mut ins, archived): (Vec<Input>, Vec<Input>) = loaded.inputs.into_iter().partition(|i| !i.library);
    let user_modules = ins.len();
    ins.extend(archived);
    let mut groups: Vec<u32> = ins.iter().map(|i| i.ns).collect();
    let mut lazy: Vec<u32> = ins.iter().map(|i| i.lazy).collect();
    let mut unwind: Vec<bool> = if opts.unwind.is_empty() { vec![] } else { ins.iter().map(|i| i.unwind).collect() };
    let mut texts: Vec<(String, String)> = ins.into_iter().map(|i| (i.name, i.text)).collect();
    if opts.posix && !opts.nostdlib {
        texts.extend(posix_modules(opts.verbose)?);
        // a C++ program: the C++ runtime and libc++, built for musl
        let cxx = texts.iter().any(|(_, t)| t.contains("_ZNSt3__1") || t.contains("_ZNKSt3__1") || t.contains("@_ZTVNSt3__1") || t.contains("@_Znwm") || t.contains("@_Znwj") || t.contains("__cxa_"));
        if cxx {
            texts.extend(runtime_modules("cxxrt", opts.verbose)?);
            texts.extend(libcxx_modules_for(opts.verbose, true)?);
        }
    } else if !opts.nostdlib {
        // libc++ when the program is C++ (it uses the std::__1 namespace)
        let cxx = texts.iter().any(|(_, t)| t.contains("_ZNSt3__1") || t.contains("_ZNKSt3__1") || t.contains("@_ZTVNSt3__1"));
        texts.extend(libc_modules(opts.verbose, cxx)?);
    }
    groups.resize(texts.len(), 0);
    lazy.resize(texts.len(), 0);
    if !unwind.is_empty() {
        unwind.resize(texts.len(), false);
    }
    let t0 = std::time::Instant::now();
    let mods: Vec<cobalt_ll::Module> = luau_lir::par_map(&texts, |(name, t)| cobalt_ll::parse_module(t).map_err(|e| format!("{name}: {e}")))
        .into_iter()
        .collect::<Result<_, _>>()?;
    phase_time("parse", t0);
    let spec = cobalt_codegen::cx::LinkSpec { groups, exports: loaded.exports, scripts: loaded.scripts };
    link(mods, user_modules, spec, lazy, unwind, opts)
}

/// COBALT_TIME=1: how long each phase of a link takes, on stderr.
fn phase_time(name: &str, t0: std::time::Instant) {
    if std::env::var("COBALT_TIME").is_ok() {
        eprintln!("cobalt: {name}: {:.1} s", t0.elapsed().as_secs_f64());
    }
}

/// Link parsed modules into Luau source.
pub fn link(mods: Vec<cobalt_ll::Module>, user_modules: usize, spec: cobalt_codegen::cx::LinkSpec, lazy: Vec<u32>, unwind: Vec<bool>, opts: &BuildOpts) -> Result<Vec<(String, String)>, String> {
    // load groups are named after their files (`vim.prog.o` -> `vim`)
    let lazy_names = opts
        .lazy
        .iter()
        .map(|p| {
            let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let n = n.strip_suffix(".o").or_else(|| n.strip_suffix(".a")).unwrap_or(&n);
            n.strip_suffix(".prog").unwrap_or(n).to_string()
        })
        .collect();
    let copts = cobalt_codegen::Options { stack_size: opts.stack_size, export_main: true, library_from: user_modules, link: spec, lazy, lazy_names, unwind };
    let t0 = std::time::Instant::now();
    let mut program = cobalt_codegen::compile(mods, &copts)?;
    phase_time("lower", t0);
    if program.exports.is_empty() {
        eprintln!("cobalt: warning: nothing is exported (define main, or mark functions with COBALT_EXPORT from <cobalt.h>)");
    }
    let t0 = std::time::Instant::now();
    program.preempt = opts.preempt_lazy;
    program.instrument = opts.profile_generate;
    if let Some(path) = &opts.native_profile {
        let work = read_native_profile(path, opts.native_coverage)?;
        program.native_profile = Some(luau_lir::ir::NativeProfile { work, budget: opts.native_budget.map(|mb| mb * 1e6) });
    }
    luau_lir::passes::optimize(&mut program);
    phase_time("optimize", t0);
    if let Some(prof) = &program.native_profile {
        let found = program.funcs.iter().filter(|f| prof.work.contains_key(&f.profile_key())).count();
        eprintln!("cobalt: native profile: {found} of {} functions listed ({} names in the profile)", program.funcs.len(), prof.work.len());
    }
    // large programs are split into several modules, unless they go to stdout
    let t0 = std::time::Instant::now();
    let files = luau_lir::emit_program_files(&program, !opts.stdout)?;
    phase_time("emit", t0);
    let t0 = std::time::Instant::now();
    // optimized builds are minified unless asked not to
    let optimized = !matches!(opts.opt.as_str(), "-O0" | "-O1" | "-Og");
    let minify = opts.minify.unwrap_or(optimized);
    let out: Vec<(String, String)> = luau_lir::par_map(&files, |(name, src)| {
        let src = if minify && !name.starts_with('@') {
            luau_lir::minify::minify_with(src, luau_lir::minify::Options { strip_local_types: false, alias_in_loops: true })
        } else {
            src.clone()
        };
        (name.clone(), src)
    });
    phase_time("minify", t0);
    Ok(out)
}

/// A profile for profile-guided native code: a line per function, `[work [calls]] key` (the
/// key is the function's `profile_key`: `name@source`, the source after the load group's name
/// in a group, `vim:alloc.c`), as `_G.COBALT_PROFILE_DUMP()` writes it; `#` starts a comment.
/// Lines of a key add up (profiles of several runs can be concatenated). Returns the work of
/// the functions that make up `coverage` percent of it (all of them at 100), the heaviest
/// first; a line without counts makes its function native in any case (infinite work).
pub fn read_native_profile(path: &Path, coverage: f64) -> Result<std::collections::HashMap<String, f64>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut sums: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // (up to two leading numbers: work, calls)
        let mut rest = line;
        let mut work: Option<f64> = None;
        for _ in 0..2 {
            let (tok, after) = rest.split_once(' ').unwrap_or((rest, ""));
            match tok.parse::<f64>() {
                Ok(v) if !after.trim().is_empty() => {
                    work.get_or_insert(v);
                    rest = after.trim_start();
                }
                _ => break,
            }
        }
        *sums.entry(rest.to_string()).or_insert(0.0) += work.unwrap_or(f64::INFINITY);
    }
    let mut entries: Vec<(f64, String)> = sums.into_iter().map(|(k, w)| (w, k)).collect();
    entries.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.1.cmp(&b.1)));
    let finite: f64 = entries.iter().map(|e| e.0).filter(|w| w.is_finite()).sum();
    let goal = finite * (coverage / 100.0).clamp(0.0, 1.0);
    let mut hot = std::collections::HashMap::new();
    let mut acc = 0.0;
    for (w, key) in entries {
        if coverage < 100.0 && w.is_finite() && acc >= goal {
            break;
        }
        if w.is_finite() {
            acc += w;
        }
        hot.insert(key, w);
    }
    Ok(hot)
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

/// With `-nostdinc` (freestanding code such as a kernel), Cobalt's C library headers stay out
/// of the search path too.
fn honor_nostdinc(mut tf: Vec<String>, flags: &[String]) -> Vec<String> {
    if !flags.iter().any(|f| f == "-nostdinc") {
        return tf;
    }
    tf.retain(|f| f != "-nostdlibinc");
    let mut out = vec![];
    let mut i = 0;
    while i < tf.len() {
        if tf[i] == "-isystem" {
            i += 2;
            continue;
        }
        out.push(tf[i].clone());
        i += 1;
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
    let mut lazy: Vec<PathBuf> = vec![];
    let mut unwind: Vec<PathBuf> = vec![];
    let mut preempt_lazy = false;
    let mut native_profile: Option<PathBuf> = None;
    let mut native_coverage = 100.0;
    let mut native_budget: Option<f64> = None;
    let mut profile_generate = std::env::var("COBALT_PROFILE_GENERATE").is_ok_and(|v| v == "1");
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-c" => compile_only = true,
            "--posix" | "-posix" => posix = true,
            // an input loaded only when first called, in a split program
            s if s.starts_with("--lazy=") => {
                inputs.push(PathBuf::from(&s[7..]));
                lazy.push(PathBuf::from(&s[7..]));
            }
            // an input whose code takes part in stack unwinding (fork); also an input, unless
            // it is one already
            s if s.starts_with("--unwind=") => unwind.push(PathBuf::from(&s[9..])),
            "--preempt-lazy" => preempt_lazy = true,
            s if s.starts_with("--native-profile=") => native_profile = Some(PathBuf::from(&s[17..])),
            s if s.starts_with("--native-coverage=") => native_coverage = s[18..].parse().unwrap_or(100.0),
            s if s.starts_with("--native-budget=") => native_budget = s[16..].parse().ok(),
            "--profile-generate" => profile_generate = true,
            // assembly text (build systems grep generated constants out of it), and
            // preprocessing: clang does these directly, with Cobalt's target flags
            "-S" | "-E" | "-M" | "-MM" => {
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
            // `-` is standard input (with `-x <language>`)
            "-" => inputs.push(PathBuf::from("-")),
            s if s.starts_with('-') => flags.push(s.to_string()),
            s => inputs.push(PathBuf::from(s)),
        }
        i += 1;
    }
    let verbose = std::env::var("COBALT_VERBOSE").is_ok();
    if preprocess || (inputs.is_empty() && !flags.is_empty()) {
        let mut cmd = Command::new(clang(cxx));
        let tf = if posix { match posix_flags_for(verbose, cxx) { Ok(f) => f, Err(e) => { eprintln!("{e}"); return 1; } } } else { target_flags(cxx) };
        cmd.args(honor_nostdinc(tf, &flags)).arg(&opt).args(&flags).args(&inputs);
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
                _ if src.as_os_str() == "-" => PathBuf::from("-.o"),
                _ => PathBuf::from(src.file_name().unwrap()).with_extension("o"),
            };
            // assembly can't become Luau; but sources that preprocess to nothing (code for
            // other architectures behind #if) give an empty object
            let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("");
            if matches!(ext, "S" | "s" | "sx" | "asm") {
                let mut cmd = Command::new(clang(false));
                cmd.args(honor_nostdinc(pflags.clone().unwrap_or_else(|| target_flags(false)), &flags)).args(&flags).arg("-E").arg("-x").arg("assembler-with-cpp").arg(src);
                let text = match cmd.output() {
                    Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
                    Ok(o) => {
                        eprint!("{}", String::from_utf8_lossy(&o.stderr));
                        return 1;
                    }
                    Err(e) => {
                        eprintln!("cobalt-cc: {e}");
                        return 1;
                    }
                };
                if text.lines().any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')) {
                    eprintln!("cobalt-cc: {}: assembly is not supported (Luau has no machine code)", src.display());
                    return 1;
                }
                let name = src.display().to_string().replace('\\', "/");
                if let Err(e) = std::fs::write(&o, format!("; ModuleID = '{name}'\nsource_filename = \"{name}\"\n")) {
                    eprintln!("cobalt-cc: {}: {e}", o.display());
                    return 1;
                }
                continue;
            }
            let this_cxx = cxx || is_cxx(src);
            let pf = if posix && this_cxx {
                match posix_flags_for(verbose, true) {
                    Ok(f) => Some(f),
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                }
            } else {
                pflags.clone()
            };
            let mut cmd = Command::new(clang(this_cxx));
            cmd.args(honor_nostdinc(pf.unwrap_or_else(|| target_flags(this_cxx)), &flags)).args(opt_flags(&opt)).args(&flags).arg("-S").arg("-emit-llvm").arg("-o").arg(&o).arg(src);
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
    for u in &unwind {
        if !inputs.contains(u) {
            inputs.push(u.clone());
        }
    }
    let opts = BuildOpts {
        inputs,
        // like cc, a.out by default (build systems look for it); the content is Luau
        out: Some(out.unwrap_or_else(|| PathBuf::from("a.out"))),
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
        lazy,
        unwind,
        preempt_lazy,
        native_profile,
        native_coverage,
        native_budget,
        profile_generate,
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

/// Clang flags for user code in `--posix` builds: musl's headers instead of Cobalt's (and for
/// C++, libc++'s on top of them).
pub fn posix_flags(verbose: bool) -> Result<Vec<String>, String> {
    posix_flags_for(verbose, false)
}

pub fn posix_flags_for(verbose: bool, cxx: bool) -> Result<Vec<String>, String> {
    let root = posix_root(verbose)?;
    let mut f = posix_base_flags();
    if cxx {
        setup(verbose)?;
        let llvm = llvm_dir();
        for d in [sysroot().join("posix/libcxx-config"), llvm.join("overlay"), llvm.join("libcxx/include")] {
            f.push("-isystem".into());
            f.push(d.to_string_lossy().into_owned());
        }
        f.extend(["-fno-threadsafe-statics", "-fexceptions", "-fcxx-exceptions", "-nostdinc++"].iter().map(|s| s.to_string()));
        // (Cobalt's cxxabi.h: its headers after musl's)
        f.push("-idirafter".into());
        f.push(sysroot().join("include").to_string_lossy().into_owned());
    }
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
        "thread/pthread_cancel.c", "thread/clone.c", "thread/synccall.c",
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
    // the 32-bit time ABI (gettimeofday, stat... by their plain names), as musl builds it for
    // i386 (COMPAT_SRC_DIRS): for code that declares them without the headers' time64 renames
    let mut compat: Vec<PathBuf> = std::fs::read_dir(musl.join("compat/time32")).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    compat.sort();
    for f in compat {
        if f.extension().is_some_and(|e| e == "c") {
            sources.push((format!("musl/compat_time32/{}", f.file_name().unwrap().to_string_lossy()), f));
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
    // which files are built (the set changes with Cobalt, not only their contents)
    for (name, _) in &sources {
        name.hash(&mut h);
    }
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

// ---- binutils for Cobalt objects ----
//
// Build systems such as the Linux kernel's combine objects with `ld -r`, linker scripts and
// `objcopy` before the final link. Cobalt's objects are LLVM IR text, so these work on
// *bundles*: text files holding IR modules plus what the final link needs to know (linker
// scripts, which symbols the bundle exports). The final link (cobalt-cc) reads them like
// objects.

pub const BUNDLE_MAGIC: &str = "!<cobalt-bundle>\n";

#[derive(Clone, Debug, Default)]
pub struct Bundle {
    pub members: Vec<BundleMember>,
    pub scripts: Vec<String>,
    /// With `Some`, only these names are visible outside the bundle (`objcopy -G`).
    pub exports: Option<Vec<String>>,
}

#[derive(Clone, Debug)]
pub enum BundleMember {
    /// An IR module; `library` for archive members linked only when needed.
    Ir { name: String, text: String, library: bool },
    /// A bundle with its own namespace, kept as a unit.
    Bundle { name: String, bundle: Bundle },
}

// records: `<kind> <length> <name>\n<bytes>\n`
pub fn write_bundle(b: &Bundle) -> String {
    let mut out = String::from(BUNDLE_MAGIC);
    let mut rec = |kind: &str, name: &str, body: &str| {
        out.push_str(&format!("{kind} {} {name}\n", body.len()));
        out.push_str(body);
        out.push('\n');
    };
    if let Some(e) = &b.exports {
        rec("exports", "-", &e.join("\n"));
    }
    for s in &b.scripts {
        rec("script", "-", s);
    }
    for m in &b.members {
        match m {
            BundleMember::Ir { name, text, library } => rec(if *library { "lib" } else { "ir" }, name, text),
            BundleMember::Bundle { name, bundle } => rec("bundle", name, &write_bundle(bundle)),
        }
    }
    out
}

pub fn parse_bundle(text: &str) -> Result<Bundle, String> {
    let mut b = Bundle::default();
    let mut rest = text.strip_prefix(BUNDLE_MAGIC).ok_or("not a Cobalt bundle")?;
    while !rest.is_empty() {
        let nl = rest.find('\n').ok_or("truncated bundle")?;
        let mut hdr = rest[..nl].splitn(3, ' ');
        let kind = hdr.next().unwrap_or("");
        let len: usize = hdr.next().and_then(|l| l.parse().ok()).ok_or("bad bundle record")?;
        let name = hdr.next().unwrap_or("").to_string();
        let body = rest.get(nl + 1..nl + 1 + len).ok_or("truncated bundle")?.to_string();
        rest = rest.get(nl + 1 + len + 1..).unwrap_or("");
        match kind {
            "exports" => b.exports = Some(body.lines().filter(|l| !l.is_empty()).map(String::from).collect()),
            "script" => b.scripts.push(body),
            "ir" | "lib" => b.members.push(BundleMember::Ir { name, text: body, library: kind == "lib" }),
            "bundle" => b.members.push(BundleMember::Bundle { name, bundle: parse_bundle(&body)? }),
            k => return Err(format!("unknown bundle record {k}")),
        }
    }
    Ok(b)
}

/// An object file's contents as a bundle (a plain IR module becomes a one-member bundle).
fn read_object_bundle(path: &Path) -> Result<Bundle, String> {
    let t = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if t.starts_with(BUNDLE_MAGIC) {
        return parse_bundle(&t).map_err(|e| format!("{}: {e}", path.display()));
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(Bundle { members: vec![BundleMember::Ir { name, text: t, library: false }], ..Default::default() })
}

/// `cobalt ld -r`: combine objects and archives into a bundle (a partial link).
pub fn ld_main(args: &[String]) -> i32 {
    let args = &expand_response_files(args)[..];
    let mut out: Option<PathBuf> = None;
    let mut relocatable = false;
    let mut whole = false;
    let mut b = Bundle::default();
    let mut lib_dirs: Vec<PathBuf> = vec![];
    let mut i = 0;
    let fail = |e: String| -> i32 {
        eprintln!("cobalt ld: {e}");
        1
    };
    // flags that take a separate value, which Cobalt ignores
    const WITH_VALUE: &[&str] = &["-m", "-z", "-e", "--entry", "-soname", "-h", "-Map", "--hash-style", "-y", "--sort-section", "-plugin", "-plugin-opt", "--build-id"];
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-o" => {
                i += 1;
                out = args.get(i).map(PathBuf::from);
            }
            "-r" | "--relocatable" | "-i" => relocatable = true,
            "--whole-archive" => whole = true,
            "--no-whole-archive" => whole = false,
            "-T" | "--script" => {
                i += 1;
                let Some(f) = args.get(i) else { return fail("-T needs a file".into()) };
                match std::fs::read_to_string(f) {
                    Ok(t) => b.scripts.push(t),
                    Err(e) => return fail(format!("{f}: {e}")),
                }
            }
            "-L" => {
                i += 1;
                if let Some(d) = args.get(i) {
                    lib_dirs.push(PathBuf::from(d));
                }
            }
            "--version" | "-v" => {
                println!("GNU ld (Cobalt) 2.42");
                return 0;
            }
            s if WITH_VALUE.contains(&s) => i += 1,
            s if s.starts_with("--script=") || (s.starts_with("-T") && s.len() > 2 && !s.starts_with("-Ttext") && !s.starts_with("-Tdata") && !s.starts_with("-Tbss")) => {
                let f = s.strip_prefix("--script=").unwrap_or_else(|| &s[2..]);
                match std::fs::read_to_string(f) {
                    Ok(t) => b.scripts.push(t),
                    Err(e) => return fail(format!("{f}: {e}")),
                }
            }
            s if s.starts_with("-L") => lib_dirs.push(PathBuf::from(&s[2..])),
            s if s.starts_with("-l") => {
                let name = format!("lib{}.a", &s[2..]);
                match lib_dirs.iter().map(|d| d.join(&name)).find(|p| p.exists()) {
                    Some(p) => {
                        if let Err(e) = add_ld_input(&mut b, &p, whole) {
                            return fail(e);
                        }
                    }
                    None => return fail(format!("cannot find -l{}", &s[2..])),
                }
            }
            s if s.starts_with('-') || s == "(" || s == ")" => {}
            s => {
                if let Err(e) = add_ld_input(&mut b, Path::new(s), whole) {
                    return fail(e);
                }
            }
        }
        i += 1;
    }
    if !relocatable {
        return fail("only partial links (-r) are done by cobalt ld; link programs with cobalt-cc".into());
    }
    let Some(out) = out else { return fail("no output file (-o)".into()) };
    match std::fs::write(&out, write_bundle(&b)) {
        Ok(()) => 0,
        Err(e) => fail(format!("{}: {e}", out.display())),
    }
}

fn add_ld_input(b: &mut Bundle, p: &Path, whole: bool) -> Result<(), String> {
    let is_archive = std::fs::File::open(p)
        .and_then(|mut f| {
            use std::io::Read;
            let mut m = [0u8; 8];
            f.read(&mut m).map(|n| n == 8 && (&m == b"!<arch>\n" || &m == b"!<thin>\n"))
        })
        .map_err(|e| format!("{}: {e}", p.display()))?;
    if is_archive {
        for (n, d) in read_archive(p)? {
            if n.starts_with("__.SYMDEF") {
                continue;
            }
            if d.starts_with(BUNDLE_MAGIC) {
                b.members.push(BundleMember::Bundle { name: n, bundle: parse_bundle(&d)? });
            } else {
                b.members.push(BundleMember::Ir { name: n, text: d, library: !whole });
            }
        }
        return Ok(());
    }
    // build systems pass empty placeholder objects
    if std::fs::metadata(p).map(|m| m.len() == 0).unwrap_or(false) {
        return Ok(());
    }
    let inner = read_object_bundle(p)?;
    if inner.exports.is_some() {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        b.members.push(BundleMember::Bundle { name, bundle: inner });
    } else {
        // a plain bundle merges into this one
        b.scripts.extend(inner.scripts);
        b.members.extend(inner.members);
    }
    Ok(())
}

/// The bytes that `.section NAME` directives of top-level `asm` put in a section (`.ascii`,
/// `.asciz`/`.string`, `.byte`), in module order.
fn module_asm_section(text: &str, section: &str, out: &mut Vec<u8>) {
    let mut cur = String::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("module asm \"") else { continue };
        let Some(body) = rest.strip_suffix('"') else { continue };
        let asm = unescape_ir(body);
        let asm = String::from_utf8_lossy(&asm).into_owned();
        let t = asm.trim();
        if let Some(s) = t.strip_prefix(".section") {
            cur = s.trim().split(|c: char| c == ',' || c.is_whitespace()).next().unwrap_or("").to_string();
        } else if t == ".text" || t == ".data" || t == ".bss" {
            cur = t.to_string();
        } else if cur == section {
            for (dir, nul) in [(".ascii", false), (".asciz", true), (".string", true)] {
                if let Some(s) = t.strip_prefix(dir) {
                    if s.starts_with(char::is_whitespace) {
                        let s = s.trim();
                        if let Some(q) = s.strip_prefix('"').and_then(|q| q.strip_suffix('"')) {
                            out.extend(unescape_gas(q));
                            if nul {
                                out.push(0);
                            }
                        }
                    }
                }
            }
            if let Some(s) = t.strip_prefix(".byte") {
                for v in s.split(',') {
                    if let Ok(n) = v.trim().parse::<i64>() {
                        out.push(n as u8);
                    }
                }
            }
        }
    }
}

/// LLVM IR string escapes (`\XX` hex, `\\`).
fn unescape_ir(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 2 < b.len() + 1 {
            if b.get(i + 1) == Some(&b'\\') {
                out.push(b'\\');
                i += 2;
                continue;
            }
            if let Some(h) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(h);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// GNU assembler string escapes.
fn unescape_gas(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        i += 1;
        match b[i] {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'0'..=b'7' => {
                let mut v = 0u32;
                let mut k = 0;
                while k < 3 && i < b.len() && (b'0'..=b'7').contains(&b[i]) {
                    v = v * 8 + (b[i] - b'0') as u32;
                    i += 1;
                    k += 1;
                }
                out.push(v as u8);
                continue;
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

fn bundle_modules<'a>(b: &'a Bundle, out: &mut Vec<&'a str>) {
    for m in &b.members {
        match m {
            BundleMember::Ir { text, .. } => out.push(text),
            BundleMember::Bundle { bundle, .. } => bundle_modules(bundle, out),
        }
    }
}

/// `cobalt objcopy`: keep only some symbols global (`-G`), or extract a section's bytes
/// (`-j SECTION -O binary`). Removing sections (`-R`) has nothing to do on IR.
pub fn objcopy_main(args: &[String]) -> i32 {
    let fail = |e: String| -> i32 {
        eprintln!("cobalt objcopy: {e}");
        1
    };
    let mut keep: Vec<String> = vec![];
    let mut only: Vec<String> = vec![];
    let mut binary = false;
    let mut files: Vec<String> = vec![];
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let value = |i: &mut usize| -> Option<String> {
            *i += 1;
            args.get(*i).cloned()
        };
        match a {
            "-G" | "--keep-global-symbol" => keep.extend(value(&mut i)),
            "-j" | "--only-section" => only.extend(value(&mut i)),
            "-O" | "--output-target" => binary = value(&mut i).as_deref() == Some("binary"),
            "-R" | "--remove-section" | "--set-section-flags" | "-I" | "--input-target" | "-B" | "-N" | "--strip-symbol" | "-K" | "-L" | "-W" => {
                value(&mut i);
            }
            s if s.starts_with("--keep-global-symbol=") => keep.push(s["--keep-global-symbol=".len()..].to_string()),
            s if s.starts_with("--keep-global-symbols=") => match std::fs::read_to_string(&s["--keep-global-symbols=".len()..]) {
                Ok(t) => keep.extend(t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with('#'))),
                Err(e) => return fail(e.to_string()),
            },
            s if s.starts_with("--only-section=") => only.push(s["--only-section=".len()..].to_string()),
            s if s.starts_with("--output-target=") => binary = &s["--output-target=".len()..] == "binary",
            s if s.starts_with("-G") && s.len() > 2 => keep.push(s[2..].to_string()),
            s if s.starts_with("-j") && s.len() > 2 => only.push(s[2..].to_string()),
            s if s.starts_with("--prefix-symbols=") => {
                if s.len() > "--prefix-symbols=".len() {
                    return fail("--prefix-symbols is not supported".into());
                }
            }
            s if s.starts_with('-') => {}
            s => files.push(s.to_string()),
        }
        i += 1;
    }
    let Some(input) = files.first() else { return fail("no input file".into()) };
    let output = files.get(1).unwrap_or(input);
    let mut b = match read_object_bundle(Path::new(input)) {
        Ok(b) => b,
        Err(e) => return fail(e),
    };
    let data = if binary {
        let mut bytes = vec![];
        let mut texts = vec![];
        bundle_modules(&b, &mut texts);
        for sec in &only {
            for t in &texts {
                module_asm_section(t, sec, &mut bytes);
            }
        }
        bytes
    } else {
        if !keep.is_empty() {
            b.exports = Some(keep);
        }
        write_bundle(&b).into_bytes()
    };
    match std::fs::write(output, data) {
        Ok(()) => 0,
        Err(e) => fail(format!("{output}: {e}")),
    }
}

/// Symbols an IR module defines and refers to: (name, defined, function, local).
fn ir_symbols(text: &str) -> Vec<(String, bool, bool, bool)> {
    let name_at = |s: &str| -> Option<String> {
        let at = s.find('@')?;
        let r = &s[at + 1..];
        if let Some(q) = r.strip_prefix('"') {
            return q.find('"').map(|e| q[..e].to_string());
        }
        let end = r.find(|c: char| !(c.is_ascii_alphanumeric() || "._$-".contains(c))).unwrap_or(r.len());
        Some(r[..end].to_string())
    };
    let mut out = vec![];
    for line in text.lines() {
        let local = line.contains(" internal ") || line.contains(" private ");
        if line.starts_with("define ") {
            if let Some(n) = name_at(line) {
                out.push((n, true, true, local));
            }
        } else if line.starts_with("declare ") {
            if let Some(n) = name_at(line) {
                if !n.starts_with("llvm.") {
                    out.push((n, false, true, false));
                }
            }
        } else if line.starts_with('@') {
            let Some(n) = name_at(line) else { continue };
            let Some(eq) = line.find(" = ") else { continue };
            let rest = &line[eq + 3..];
            let local = rest.starts_with("internal ") || rest.starts_with("private ");
            if n.starts_with("llvm.") {
                continue;
            }
            let decl = rest.starts_with("external ") || rest.starts_with("extern_weak ");
            out.push((n, !decl, false, local));
        }
    }
    out
}

/// `cobalt nm`: the symbols of Cobalt objects, bundles and archives, in nm's format (Cobalt
/// objects have no addresses: they are all 0).
pub fn nm_main(args: &[String]) -> i32 {
    let mut files = vec![];
    let mut undefined_only = false;
    let mut defined_only = false;
    let mut extern_only = false;
    for a in args {
        match a.as_str() {
            "-u" | "--undefined-only" => undefined_only = true,
            "--defined-only" | "-U" => defined_only = true,
            "-g" | "--extern-only" => extern_only = true,
            s if s.starts_with('-') => {}
            s => files.push(s.to_string()),
        }
    }
    if files.is_empty() {
        files.push("a.out".into());
    }
    let print = |text: &str| {
        let mut syms = ir_symbols(text);
        syms.sort_by(|a, b| a.0.cmp(&b.0));
        for (n, def, func, local) in syms {
            if (undefined_only && def) || (defined_only && !def) || (extern_only && local) {
                continue;
            }
            if def {
                let t = match (func, local) {
                    (true, false) => 'T',
                    (true, true) => 't',
                    (false, false) => 'D',
                    (false, true) => 'd',
                };
                println!("00000000 {t} {n}");
            } else {
                println!("         U {n}");
            }
        }
    };
    let mut status = 0;
    for f in &files {
        let p = Path::new(f);
        if let Ok(members) = read_archive(p) {
            for (n, d) in members {
                println!("\n{n}:");
                if d.starts_with(BUNDLE_MAGIC) {
                    if let Ok(b) = parse_bundle(&d) {
                        let mut texts = vec![];
                        bundle_modules(&b, &mut texts);
                        texts.iter().for_each(|t| print(t));
                    }
                } else {
                    print(&d);
                }
            }
            continue;
        }
        match read_object_bundle(p) {
            Ok(b) => {
                let mut texts = vec![];
                bundle_modules(&b, &mut texts);
                if files.len() > 1 {
                    println!("\n{f}:");
                }
                texts.iter().for_each(|t| print(t));
            }
            Err(e) => {
                eprintln!("cobalt nm: {e}");
                status = 1;
            }
        }
    }
    status
}
