//! Validate Kernel ML and report source-oriented diagnostics.
//!
//! Usage:
//!   kml-lint path/to/file.kml [...]
//!   kml-lint --json path/to/file.kml
//!   kml-lint --wiki-links path/to/file.kml
//!   cat file.kml | kml-lint

use kml_wasm::{json_optional_string, json_string, CompileOptions, SourceDiagnostic};
use std::io::Read;

struct Input {
    path: Option<String>,
    source: String,
}

fn diagnostic_json(path: Option<&str>, diagnostic: &SourceDiagnostic) -> String {
    format!(
        concat!(
            "{{",
            "\"path\":{path},",
            "\"severity\":\"error\",",
            "\"message\":{message},",
            "\"help\":{help},",
            "\"offset\":{offset},",
            "\"line\":{line},",
            "\"column\":{column},",
            "\"line_text\":{line_text}",
            "}}"
        ),
        path = json_optional_string(path),
        message = json_string(&diagnostic.message),
        help = json_optional_string(diagnostic.help.as_deref()),
        offset = diagnostic.offset,
        line = diagnostic.line,
        column = diagnostic.column,
        line_text = json_string(&diagnostic.line_text),
    )
}

fn read_inputs(paths: &[String]) -> Result<Vec<Input>, String> {
    if paths.is_empty() {
        let mut source = String::new();
        std::io::stdin()
            .read_to_string(&mut source)
            .map_err(|error| format!("Failed to read stdin: {error}"))?;
        return Ok(vec![Input { path: None, source }]);
    }

    paths
        .iter()
        .map(|path| {
            std::fs::read_to_string(path)
                .map(|source| Input {
                    path: Some(path.clone()),
                    source,
                })
                .map_err(|error| format!("Failed to read {path}: {error}"))
        })
        .collect()
}

fn main() {
    let mut json = false;
    let mut options = CompileOptions::default();
    let mut paths = Vec::new();
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--json" => json = true,
            "--help" | "-h" => {
                println!(
                    "Usage: kml-lint [--json] [--wiki-links] [path.kml ...]\n\
                     With no paths, reads Kernel ML from stdin."
                );
                return;
            }
            argument if options.apply_flag(argument) => {}
            argument if argument.starts_with('-') => {
                eprintln!("Unknown option: {argument}");
                std::process::exit(2);
            }
            _ => paths.push(argument),
        }
    }

    let inputs = read_inputs(&paths).unwrap_or_else(|message| {
        eprintln!("{message}");
        std::process::exit(2);
    });
    let mut rendered_json = Vec::new();
    let mut diagnostic_count = 0usize;

    for input in inputs {
        let diagnostics = kml_wasm::lint_with(&input.source, options);
        diagnostic_count += diagnostics.len();
        for diagnostic in diagnostics {
            if json {
                rendered_json.push(diagnostic_json(input.path.as_deref(), &diagnostic));
            } else {
                eprintln!("{}", diagnostic.render(input.path.as_deref()));
            }
        }
    }

    if json {
        println!("[{}]", rendered_json.join(","));
    }
    if diagnostic_count > 0 {
        std::process::exit(1);
    }
}
