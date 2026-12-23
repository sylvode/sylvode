//! Exports or verifies the static form field contract v2 artifacts under `contracts/forms/v2/`
//! (`C02`).
//!
//! Usage:
//!   `cargo run -p api --bin export_field_contracts -- --write`
//!   `cargo run -p api --bin export_field_contracts -- --check`

use std::path::PathBuf;

use api::forms::types::{generate_typescript_contract, static_v1_snapshot, static_v2_document, v2_json_schema_bundle};

#[allow(clippy::print_stdout, clippy::print_stderr)]
fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args.first().map_or("--check", String::as_str);
    let out_dir = args
        .get(1)
        .map_or_else(|| PathBuf::from("contracts/forms/v2"), PathBuf::from);

    let v1_json = match serde_json::to_string_pretty(&static_v1_snapshot()) {
        Ok(s) => format!("{s}\n"),
        Err(e) => {
            eprintln!("failed to serialize v1 snapshot: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let v2_json = match serde_json::to_string_pretty(&static_v2_document()) {
        Ok(s) => format!("{s}\n"),
        Err(e) => {
            eprintln!("failed to serialize v2 catalog: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let schema_json = match serde_json::to_string_pretty(&v2_json_schema_bundle()) {
        Ok(s) => format!("{s}\n"),
        Err(e) => {
            eprintln!("failed to serialize v2 json schema: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let ts_code = generate_typescript_contract();

    let files = [
        ("field-types-v1-snapshot.json", v1_json),
        ("field-types-v2.json", v2_json),
        ("field-types-v2.schema.json", schema_json),
        ("field-types-v2.ts", ts_code),
    ];

    match mode {
        "--write" => {
            if let Err(e) = std::fs::create_dir_all(&out_dir) {
                eprintln!("failed to create {}: {e}", out_dir.display());
                return std::process::ExitCode::FAILURE;
            }
            for (name, content) in files {
                let path = out_dir.join(name);
                if let Err(e) = std::fs::write(&path, content) {
                    eprintln!("failed to write {}: {e}", path.display());
                    return std::process::ExitCode::FAILURE;
                }
                println!("wrote {}", path.display());
            }
            std::process::ExitCode::SUCCESS
        }
        "--check" => {
            let mut drifted = false;
            for (name, expected) in files {
                let path = out_dir.join(name);
                match std::fs::read_to_string(&path) {
                    Ok(actual) if actual == expected => {}
                    Ok(_) => {
                        eprintln!("contract drift detected in {}", path.display());
                        drifted = true;
                    }
                    Err(e) => {
                        eprintln!("missing contract artifact {}: {e}", path.display());
                        drifted = true;
                    }
                }
            }
            if drifted {
                eprintln!("run `cargo run -p api --bin export_field_contracts -- --write` to update");
                std::process::ExitCode::FAILURE
            } else {
                println!("contracts/forms/v2 up to date (4 files verified)");
                std::process::ExitCode::SUCCESS
            }
        }
        other => {
            eprintln!("usage: export_field_contracts [--write|--check] [out_dir] (got {other})");
            std::process::ExitCode::from(2)
        }
    }
}
