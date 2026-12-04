//! `cobalt-cc`: a clang-compatible compiler driver targeting Luau, for make and CMake
//! (`CC=cobalt-cc`, `CXX=cobalt-cxx`). `-c` writes Cobalt objects (LLVM IR); linking writes Luau.
#[path = "../driver.rs"]
#[allow(dead_code)]
mod driver;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // also C++ when invoked through a `cobalt-c++` link
    let argv0 = std::env::args().next().unwrap_or_default();
    let cxx = std::path::Path::new(&argv0).file_name().is_some_and(|n| n.to_string_lossy().contains("++"));
    std::process::exit(driver::cc_main(&args, cxx));
}
