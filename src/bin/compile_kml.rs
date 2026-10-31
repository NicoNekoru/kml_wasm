//! Compile a .kml file to HTML (body snippet). Used to generate showcase-snippet.html and for local testing.
//!
//! Usage:
//!   cargo run --bin compile_kml -- path/to/file.kml
//!   cargo run --bin compile_kml -- < path/to/file.kml

use std::io::Read;

fn main() {
    let source = match std::env::args().nth(1) {
        Some(path) => std::fs::read_to_string(&path).unwrap_or_else(|e| {
            eprintln!("Failed to read {}: {}", path, e);
            std::process::exit(1);
        }),
        None => {
            let mut s = String::new();
            if std::io::stdin().read_to_string(&mut s).is_err() {
                eprintln!("Failed to read stdin");
                std::process::exit(1);
            }
            s
        }
    };
    match kml_wasm::compile_inner(&source) {
        Ok(html) => print!("{}", html),
        Err(e) => {
            let path = std::env::args().nth(1);
            eprintln!(
                "{}",
                kml_wasm::format_compile_error(&source, &e, path.as_deref())
            );
            std::process::exit(1);
        }
    }
}
