//! Compile a .kml file to HTML (body snippet). Used to generate showcase-snippet.html and for local testing.
//!
//! Usage:
//!   cargo run --bin compile_kml -- [--safe] [--wiki-links] path/to/file.kml
//!   cargo run --bin compile_kml -- [--safe] [--wiki-links] < path/to/file.kml

use kml_wasm::CompileOptions;
use std::io::Read;

fn main() {
    let mut options = CompileOptions::default();
    let path = std::env::args()
        .skip(1)
        .filter(|argument| !options.apply_flag(argument))
        .last();
    let source = match &path {
        Some(path) => std::fs::read_to_string(path).unwrap_or_else(|e| {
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
    match kml_wasm::compile_with(&source, options, None) {
        Ok(html) => print!("{}", html),
        Err(e) => {
            eprintln!(
                "{}",
                kml_wasm::format_compile_error(&source, &e, path.as_deref())
            );
            std::process::exit(1);
        }
    }
}
