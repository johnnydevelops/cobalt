//! Parse `.ll` files and print a summary: `cargo run -p cobalt_ll --example llparse -- a.ll ...`
fn main() {
    let mut failed = false;
    for path in std::env::args().skip(1) {
        let text = std::fs::read_to_string(&path).unwrap();
        match cobalt_ll::parse_module(&text) {
            Ok(m) => {
                let defs = m.functions.iter().filter(|f| !f.is_decl()).count();
                let instrs: usize = m.functions.iter().flat_map(|f| &f.blocks).map(|b| b.instrs.len()).sum();
                println!("{path}: {} globals, {defs} functions ({} decls), {instrs} instructions, {} types", m.globals.len(), m.functions.len() - defs, m.types.len());
                if std::env::var("DUMP").is_ok() {
                    println!("{m:#?}");
                }
            }
            Err(e) => {
                failed = true;
                println!("{path}: ERROR {e}");
            }
        }
    }
    std::process::exit(failed as i32);
}
