use std::{fmt::Write as _, fs, path::Path, process::Command};

use serde_json::Value;

#[test]
fn typed_source_round_trips_data_formats_in_native_and_decoded_awbc() {
    let project = tempfile::tempdir().unwrap();
    let manifest = project.path().join("arcw.toml");
    let mut launch = String::from(
        r#"schema = 1
default-profile = "json"

[package]
id = "org.arcweft.tests.runtime-data-formats"
version = "0.1.0"
"#,
    );
    let formats = [
        "Json",
        "ArcweftBinary",
        "ArrowIpc",
        "Parquet",
        "Avro",
        "Toml",
        "Yaml",
        "MessagePack",
        "Cbor",
        "Csv",
    ];
    for format in formats {
        let profile = format.to_ascii_lowercase();
        let file = format!("{profile}.arcw");
        let (document, value_type, input, output) = if format == "Toml" {
            (
                "struct SampleDocument { rows: Vec<SampleRow> }\n",
                "SampleDocument",
                "SampleDocument { rows = rows }",
                "decoded.rows",
            )
        } else {
            ("", "Vec<SampleRow>", "rows", "decoded")
        };
        fs::write(
            project.path().join(&file),
            format!(
                r#"struct SampleRow {{ value: i64 }}
{document}entry cli @entry.main {{ goto @flow.main }}
flow main() -> Result<i64, DataError> {{
    let rows: Vec<SampleRow> = [SampleRow {{ value = 42i64 }}]
    let bytes = try data.encode({input}, .{format}, data.shape<{value_type}>())
    let decoded = try data.decode(bytes, .{format}, data.shape<{value_type}>())
    let value = {output}[0].value
    assert.check(value == 42i64)
    return Ok(value)
}}
"#,
            ),
        )
        .unwrap();
        write!(
            launch,
            "\n[profiles.{profile}]\nkind = \"cli\"\nentry = \"@entry.main\"\nsource = \"{file}\"\n",
        )
        .unwrap();
    }
    fs::write(&manifest, launch).unwrap();

    for format in formats {
        assert_data_runtime(&manifest, &format.to_ascii_lowercase());
    }
}

#[test]
fn dynamic_data_value_and_typed_decode_error_use_the_standard_owners() {
    let project = tempfile::tempdir().unwrap();
    let manifest = project.path().join("arcw.toml");
    fs::write(
        &manifest,
        r#"schema = 1
default-profile = "dynamic"

[package]
id = "org.arcweft.tests.runtime-dynamic-data"
version = "0.1.0"

[profiles.dynamic]
kind = "cli"
entry = "@entry.main"
source = "dynamic.arcw"
"#,
    )
    .unwrap();
    fs::write(
        project.path().join("dynamic.arcw"),
        r#"entry cli @entry.main { goto @flow.main }
flow main() -> Result<String, DataError> {
    let original: DataValue = .String("dynamic")
    let bytes = try data.encode(original, .Json)
    let decoded = try data.decode(bytes, .Json)
    let value = match decoded {
        .String(text) => text
        _ => ""
    }
    assert.check(value == "dynamic")
    let incompatible = data.decode(bytes, .Json, data.shape<bool>())
    let rejected = match incompatible {
        .Err(error) => match error.kind {
            .InvalidType => true
            _ => false
        }
        .Ok(_) => false
    }
    assert.check(rejected)
    return Ok(value)
}
"#,
    )
    .unwrap();
    assert_data_runtime(&manifest, "dynamic");
}

fn assert_data_runtime(manifest: &Path, profile: &str) {
    for executor in ["bytecode-vm", "aot", "awbc-product"] {
        let result = Command::new(env!("CARGO_BIN_EXE_arcw"))
            .args(["run", "--manifest-path"])
            .arg(manifest)
            .args([
                "--profile",
                profile,
                "--runner",
                "headless",
                "--executor",
                executor,
                "--steps",
                "512",
                "--mode",
                "one-op",
                "--max-ops",
                "1",
                "--json",
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{profile} via {executor}\n{}\n{}",
            String::from_utf8_lossy(&result.stderr),
            String::from_utf8_lossy(&result.stdout),
        );
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["outcome"], "completed");
        assert_eq!(report["return_value"], ".Ok(...)");
        let steps = report["steps"].as_array().unwrap();
        assert!(!steps.is_empty());
        assert!(
            steps.iter().all(|step| {
                step["stats"]["executed_ops"].as_u64().unwrap() <= 1
                    && step["diagnostics"].as_array().unwrap().is_empty()
                    && step["assertion_failures"].as_array().unwrap().is_empty()
            }),
            "{profile} via {executor}: {report}"
        );
    }
}
