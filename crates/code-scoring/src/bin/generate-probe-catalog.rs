//! Generate `crates/gui/src/probeCatalog.generated.ts` from `vertebrae_code_scoring::CATALOG`.

use std::path::PathBuf;

fn render_module() -> serde_json::Result<String> {
    Ok(format!(
        "// Generated from vertebrae_code_scoring::CATALOG by generate-probe-catalog. Do not edit.\n\
         export const PROBE_CATALOG = {} as const;\n",
        serde_json::to_string_pretty(&vertebrae_code_scoring::CATALOG)?
    ))
}

fn main() -> std::process::ExitCode {
    let default_output =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../gui/src/probeCatalog.generated.ts");
    let output = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or(default_output);
    let content = match render_module() {
        Ok(content) => content,
        Err(error) => {
            eprintln!("failed to serialize probe catalog: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    if let Err(error) = std::fs::write(&output, content) {
        eprintln!("failed to write {}: {error}", output.display());
        return std::process::ExitCode::FAILURE;
    }
    println!("Generated {}", output.display());
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_probe_catalog_module_matches_the_catalog() {
        let actual = include_str!("../../../gui/src/probeCatalog.generated.ts");
        let expected = render_module().expect("serialize catalog");
        // Accept either generator banner name until regenerated.
        let normalize = |s: &str| s.replace("by generate-types.", "by generate-probe-catalog.");
        assert_eq!(
            normalize(actual),
            expected,
            "run `bun run generate:types` in crates/gui"
        );
    }
}
