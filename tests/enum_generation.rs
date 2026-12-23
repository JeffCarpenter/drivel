use std::{
    collections::{HashMap, HashSet},
    io::Write,
    process::{Command, Stdio},
};

use drivel::{infer_schema, produce, EnumInference, InferenceOptions, SchemaState, StringType};
use serde_json::{json, Value};

fn empty_string_enum() -> SchemaState {
    SchemaState::String(StringType::Enum {
        variants: HashSet::new(),
    })
}

#[test]
fn public_produce_falls_back_for_empty_enum() {
    assert_eq!(produce(&empty_string_enum(), 1), json!(""));
}

#[test]
fn public_produce_falls_back_for_nested_empty_enum() {
    let schema = SchemaState::Object {
        required: HashMap::from([(
            "values".to_owned(),
            SchemaState::Array {
                min_length: 2,
                max_length: 2,
                schema: Box::new(empty_string_enum()),
            },
        )]),
        optional: HashMap::new(),
    };

    assert_eq!(produce(&schema, 1), json!({"values": ["", ""]}));
}

#[test]
fn public_produce_selects_populated_enum_member() {
    let schema = SchemaState::String(StringType::Enum {
        variants: ["red".to_owned(), "blue".to_owned()].into_iter().collect(),
    });

    let generated = produce(&schema, 1);

    assert!(matches!(generated.as_str(), Some("red" | "blue")));
}

#[test]
fn mixed_specialized_strings_infer_and_generate_with_zero_minimum() {
    let options = InferenceOptions {
        enum_inference: Some(EnumInference {
            max_unique_ratio: 0.1,
            min_sample_size: 0,
        }),
    };
    let schema = infer_schema(
        json!(["user@example.com", "https://example.com/path"]),
        &options,
    );

    let generated = produce(&schema, 2);
    let values = generated
        .as_array()
        .expect("root array should be preserved");

    assert_eq!(values.len(), 2);
    assert!(values.iter().all(Value::is_string));
}

#[test]
fn cli_generates_repeated_strings_from_piped_mixed_input() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_drivel"))
        .args([
            "--infer-enum",
            "--enum-min-n",
            "0",
            "produce",
            "--n-repeat",
            "3",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("drivel CLI should start");

    child
        .stdin
        .as_mut()
        .expect("stdin pipe should be available")
        .write_all(br#"["user@example.com", "https://example.com/path"]"#)
        .expect("mixed input should be written");

    let output = child.wait_with_output().expect("CLI should finish");
    assert!(
        output.status.success(),
        "CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let generated: Value =
        serde_json::from_slice(&output.stdout).expect("stdout should contain JSON");
    let values = generated.as_array().expect("stdout should be a root array");

    assert_eq!(values.len(), 3);
    assert!(values.iter().all(Value::is_string));
}
