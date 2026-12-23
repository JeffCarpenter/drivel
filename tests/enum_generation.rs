use std::{
    collections::{HashMap, HashSet},
    io::Write,
    process::{Command, Output, Stdio},
};

use drivel::{
    infer_schema, produce, try_produce, EmptyStringEnumError, EnumInference, InferenceOptions,
    SchemaState, StringType,
};
use serde_json::{json, Value};

fn empty_string_enum() -> SchemaState {
    SchemaState::String(StringType::Enum {
        variants: HashSet::new(),
    })
}

#[test]
fn checked_enum_construction_rejects_empty_variants() {
    assert_eq!(
        StringType::try_enum(HashSet::new()),
        Err(EmptyStringEnumError)
    );

    let variants = HashSet::from(["red".to_owned()]);
    assert_eq!(
        StringType::try_enum(variants.clone()),
        Ok(StringType::Enum { variants })
    );
}

#[test]
fn checked_produce_rejects_direct_empty_enum() {
    assert_eq!(
        try_produce(&empty_string_enum(), 1),
        Err(EmptyStringEnumError)
    );
}

#[test]
fn checked_produce_rejects_optional_nullable_empty_enum() {
    let schema = SchemaState::Object {
        required: HashMap::new(),
        optional: HashMap::from([(
            "value".to_owned(),
            SchemaState::Nullable(Box::new(empty_string_enum())),
        )]),
    };

    assert_eq!(try_produce(&schema, 1), Err(EmptyStringEnumError));
}

#[test]
fn checked_produce_rejects_empty_enum_in_zero_length_array() {
    let schema = SchemaState::Array {
        min_length: 0,
        max_length: 0,
        schema: Box::new(empty_string_enum()),
    };

    assert_eq!(try_produce(&schema, 1), Err(EmptyStringEnumError));
}

#[test]
fn checked_produce_accepts_enum_containing_empty_string() {
    let schema = SchemaState::String(
        StringType::try_enum(HashSet::from([String::new()]))
            .expect("a singleton empty-string enum is nonempty"),
    );

    assert_eq!(try_produce(&schema, 1), Ok(json!("")));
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
    assert_eq!(try_produce(&schema, 1), Err(EmptyStringEnumError));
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
fn zero_minimum_infers_nonempty_enum_from_observations() {
    let options = InferenceOptions {
        enum_inference: Some(EnumInference {
            max_unique_ratio: 0.5,
            min_sample_size: 0,
        }),
    };
    let schema = infer_schema(json!(["red", "red"]), &options);

    match &schema {
        SchemaState::Array { schema, .. } => match schema.as_ref() {
            SchemaState::String(StringType::Enum { variants }) => {
                assert_eq!(variants, &HashSet::from(["red".to_owned()]));
            }
            _ => panic!("observed strings should infer a string enum"),
        },
        _ => panic!("input array should infer an array schema"),
    }

    assert_eq!(try_produce(&schema, 2), Ok(json!(["red", "red"])));
}

fn run_cli(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_drivel"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("drivel CLI should start");

    child
        .stdin
        .take()
        .expect("stdin pipe should be available")
        .write_all(input)
        .expect("input should be written");

    child.wait_with_output().expect("CLI should finish")
}

fn mixed_input_json(args: &[&str]) -> Value {
    let output = run_cli(args, br#"["user@example.com", "https://example.com/path"]"#);
    assert!(
        output.status.success(),
        "CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    serde_json::from_slice(&output.stdout).expect("stdout should contain JSON")
}

#[test]
fn cli_generates_repeated_strings_from_piped_mixed_input() {
    let generated = mixed_input_json(&[
        "--infer-enum",
        "--enum-min-n",
        "0",
        "produce",
        "--n-repeat",
        "3",
    ]);
    let values = generated.as_array().expect("stdout should be a root array");

    assert_eq!(values.len(), 3);
    assert!(values.iter().all(Value::is_string));
}

#[test]
fn cli_describes_mixed_strings_without_empty_enum() {
    let schema = mixed_input_json(&[
        "--infer-enum",
        "--enum-min-n",
        "0",
        "describe",
        "--json-schema",
    ]);
    assert_eq!(schema["type"], "array");
    assert_eq!(schema["items"], json!({"type": "string"}));
}

#[test]
fn cli_rejects_explicit_empty_enum_without_writing_json() {
    let output = run_cli(
        &["--from-schema", "produce"],
        br#"{"type":"string","enum":[]}"#,
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("enum array cannot be empty"));
}
