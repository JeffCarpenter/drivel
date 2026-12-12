use std::io::Write;
use std::process::{Command, Output, Stdio};

const BIDI_CONTROLS: &str =
    "\u{061c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}";
const ESCAPED_BIDI_CONTROLS: &str = "\\u{61c}\\u{200e}\\u{200f}\\u{202a}\\u{202b}\\u{202c}\\u{202d}\\u{202e}\\u{2066}\\u{2067}\\u{2068}\\u{2069}";

fn hostile_text(prefix: &str) -> String {
    format!("{prefix}\n\u{001b}[31m\u{009b}31m{BIDI_CONTROLS}")
}

fn escaped_hostile_text(prefix: &str) -> String {
    format!("{prefix}\\n\\u{{1b}}[31m\\u{{9b}}31m{ESCAPED_BIDI_CONTROLS}")
}

fn run_drivel(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_drivel"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("drivel binary should start");

    child
        .stdin
        .take()
        .expect("stdin should be piped")
        .write_all(input.as_bytes())
        .expect("test input should be written");

    child.wait_with_output().expect("drivel should finish")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("stdout should be UTF-8")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("stderr should be UTF-8")
}

#[test]
fn describe_escapes_hostile_object_key() {
    let key = hostile_text("field");
    let input = serde_json::Value::Object(
        [(key.clone(), serde_json::Value::Bool(true))]
            .into_iter()
            .collect(),
    )
    .to_string();
    let output = run_drivel(&["describe"], &input);

    assert!(output.status.success());
    assert_eq!(stderr(&output), "");
    assert_eq!(
        stdout(&output),
        format!("{{\n  \"{}\": boolean\n}}\n", escaped_hostile_text("field"))
    );
}

#[test]
fn describe_escapes_hostile_enum_value() {
    let variant = hostile_text("ready");
    let input = serde_json::json!({ "type": "string", "enum": [variant] }).to_string();
    let output = run_drivel(&["--from-schema", "describe"], &input);

    assert!(output.status.success());
    assert_eq!(stderr(&output), "");
    assert_eq!(
        stdout(&output),
        format!("string (enum: {})\n", escaped_hostile_text("ready"))
    );
}

#[test]
fn schema_warning_escapes_hostile_format() {
    let format_name = hostile_text("custom");
    let input = serde_json::json!({ "type": "string", "format": format_name }).to_string();
    let output = run_drivel(&["--from-schema", "describe"], &input);

    assert!(output.status.success());
    assert_eq!(stdout(&output), "string (length unknown)\n");
    assert_eq!(
        stderr(&output),
        format!(
            "Warning: Unsupported string format '{}', using basic string type\n",
            escaped_hostile_text("custom")
        )
    );
}

#[test]
fn schema_error_escapes_hostile_type() {
    let type_name = hostile_text("forged");
    let input = serde_json::json!({ "type": type_name }).to_string();
    let output = run_drivel(&["--from-schema", "describe"], &input);

    assert!(!output.status.success());
    assert_eq!(stdout(&output), "");
    assert_eq!(
        stderr(&output),
        format!(
            "Error parsing JSON Schema: Unsupported JSON Schema feature: Type '{}' not supported yet\n",
            escaped_hostile_text("forged")
        )
    );
}

#[test]
fn json_schema_output_round_trips_original_values() {
    let key = hostile_text("field");
    let variant = hostile_text("ready");
    let mut properties = serde_json::Map::new();
    properties.insert(
        key.clone(),
        serde_json::json!({
            "type": "string",
            "enum": [variant.clone()]
        }),
    );
    let input = serde_json::json!({
        "type": "object",
        "properties": properties,
        "required": [key.clone()]
    })
    .to_string();
    let output = run_drivel(&["--from-schema", "describe", "--json-schema"], &input);

    assert!(output.status.success());
    assert_eq!(stderr(&output), "");

    let document: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("stdout should be valid JSON Schema");
    let property = document
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .and_then(|properties| properties.get(&key))
        .expect("original property key should round-trip");
    assert_eq!(property.get("enum"), Some(&serde_json::json!([variant])));
    assert_eq!(document.get("required"), Some(&serde_json::json!([key])));
}

#[test]
fn malformed_input_has_a_single_line_diagnostic() {
    let input = "[\"bad\u{202e}\u{001b}\u{009b}";
    for args in [&["describe"][..], &["--from-schema", "describe"][..]] {
        let output = run_drivel(args, input);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let message = stderr(&output);
        assert!(message.starts_with("Error parsing input"));
        let line = message.strip_suffix('\n').expect("diagnostic newline");
        assert!(!line.chars().any(char::is_control));
        assert!(!line.contains('\u{202e}'));
    }
}

#[test]
fn enum_display_separates_multiple_values() {
    let variants = ["a\n".to_owned(), "b".to_owned()].into_iter().collect();
    let rendered = drivel::StringType::Enum { variants }.to_string();
    assert!(rendered == "string (enum: a\\n, b)" || rendered == "string (enum: b, a\\n)");
}
