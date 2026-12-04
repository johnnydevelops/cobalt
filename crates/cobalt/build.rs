//! Embed the sysroot (headers, C library and C++ runtime sources) in the binary, so an
//! installed `cobalt` doesn't depend on the source tree.
use std::path::Path;

fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            walk(&p, base, out);
        } else {
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            out.push(format!("    ({rel:?}, include_bytes!({:?})),", p.canonicalize().unwrap()));
            println!("cargo:rerun-if-changed={}", p.display());
        }
    }
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sysroot");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut lines = vec![];
    walk(&root, &root, &mut lines);
    let src = format!("pub static SYSROOT: &[(&str, &[u8])] = &[\n{}\n];\n", lines.join("\n"));
    std::fs::write(Path::new(&std::env::var("OUT_DIR").unwrap()).join("sysroot_files.rs"), src).unwrap();
}
