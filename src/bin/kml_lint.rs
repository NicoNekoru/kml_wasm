//! Validate Kernel ML and report source-oriented diagnostics.
//!
//! Usage:
//!   kml-lint path/to/file.kml [...]
//!   kml-lint --json path/to/file.kml
//!   cat file.kml | kml-lint

use kml_wasm::SourceDiagnostic;
use std::io::Read;

struct Input {
    path: Option<String>,
    source: String,
}

fn json_string(value: &str) -> String {
    let mut output = String::with_capacity(value.len() + 2);
    output.push('"');
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\u{08}' => output.push_str("\\b"),
            '\u{0c}' => output.push_str("\\f"),
            character if character.is_control() => {
                output.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => output.push(character),
        }
    }
    output.push('"');
    output
}

fn diagnostic_json(path: Option<&str>, diagnostic: &SourceDiagnostic) -> String {
    let path = path.map(json_string).unwrap_or_else(|| "null".to_string());
    let help = diagnostic
        .help
        .as_deref()
        .map(json_string)
        .unwrap_or_else(|| "null".to_string());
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
        path = path,
        message = json_string(&diagnostic.message),
        help = help,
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
    let mut paths = Vec::new();
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--json" => json = true,
            "--help" | "-h" => {
                println!(
                    "Usage: kml-lint [--json] [path.kml ...]\n\
                     With no paths, reads Kernel ML from stdin."
                );
                return;
            }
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
        let diagnostics = kml_wasm::lint_source(&input.source);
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
