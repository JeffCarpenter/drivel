use crate::schema::{escape_terminal_text, NumberType, SchemaState, StringType};
use serde_json::{Map, Number, Value};
use std::fmt;

type ObjectProperties = (
    std::collections::HashMap<String, SchemaState>,
    std::collections::HashMap<String, SchemaState>,
);

#[derive(Debug)]
pub enum ParseSchemaError {
    InvalidSchema(String),
    UnsupportedFeature(String),
    ValidationFailed(String),
}

impl fmt::Display for ParseSchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseSchemaError::InvalidSchema(msg) => {
                write!(f, "Invalid JSON Schema: {}", escape_terminal_text(msg))
            }
            ParseSchemaError::UnsupportedFeature(msg) => {
                write!(
                    f,
                    "Unsupported JSON Schema feature: {}",
                    escape_terminal_text(msg)
                )
            }
            ParseSchemaError::ValidationFailed(msg) => {
                write!(f, "Validation failed: {}", escape_terminal_text(msg))
            }
        }
    }
}

impl std::error::Error for ParseSchemaError {}

pub fn parse_json_schema(schema_json: &Value) -> Result<SchemaState, ParseSchemaError> {
    let schema_obj = schema_json
        .as_object()
        .ok_or_else(|| ParseSchemaError::InvalidSchema("Schema must be an object".to_string()))?;

    if let Some(any_of) = schema_obj.get("anyOf") {
        if let Some(nullable_schema) = try_parse_nullable_anyof_oneof(any_of)? {
            return Ok(nullable_schema);
        }
        return Err(ParseSchemaError::UnsupportedFeature(
            "anyOf patterns other than nullable not supported yet".to_string(),
        ));
    }

    if let Some(one_of) = schema_obj.get("oneOf") {
        if let Some(nullable_schema) = try_parse_nullable_anyof_oneof(one_of)? {
            return Ok(nullable_schema);
        }
        return Err(ParseSchemaError::UnsupportedFeature(
            "oneOf patterns other than nullable not supported yet".to_string(),
        ));
    }

    let type_field = schema_obj.get("type").ok_or_else(|| {
        ParseSchemaError::InvalidSchema(
            "Schema must have a 'type' field, 'anyOf', or 'oneOf'".to_string(),
        )
    })?;

    // Handle nullable types (arrays) vs single types (strings)
    if let Some(type_array) = type_field.as_array() {
        parse_nullable_type(schema_obj, type_array)
    } else if let Some(type_str) = type_field.as_str() {
        parse_single_type(schema_obj, type_str)
    } else {
        Err(ParseSchemaError::InvalidSchema(
            "Type field must be a string or array".to_string(),
        ))
    }
}

fn parse_single_type(
    schema_obj: &Map<String, Value>,
    type_str: &str,
) -> Result<SchemaState, ParseSchemaError> {
    match type_str {
        "string" => parse_string_type(schema_obj),
        "number" => parse_number_type(schema_obj, false),
        "integer" => parse_number_type(schema_obj, true),
        "boolean" => Ok(SchemaState::Boolean),
        "null" => Ok(SchemaState::Null),
        "object" => parse_object_type(schema_obj),
        "array" => parse_array_type(schema_obj),
        _ => Err(ParseSchemaError::UnsupportedFeature(format!(
            "Type '{}' not supported yet",
            type_str
        ))),
    }
}

fn parse_nullable_type(
    schema_obj: &Map<String, Value>,
    type_array: &[Value],
) -> Result<SchemaState, ParseSchemaError> {
    if type_array.len() != 2 {
        return Err(ParseSchemaError::UnsupportedFeature(
            "Only nullable types with exactly 2 elements are supported".to_string(),
        ));
    }

    let mut non_null_type = None;
    let mut has_null = false;

    for type_value in type_array {
        if let Some(type_str) = type_value.as_str() {
            if type_str == "null" {
                has_null = true;
            } else if non_null_type.is_none() {
                non_null_type = Some(type_str);
            } else {
                return Err(ParseSchemaError::UnsupportedFeature(
                    "Only one non-null type is supported in nullable types".to_string(),
                ));
            }
        } else {
            return Err(ParseSchemaError::InvalidSchema(
                "All type array elements must be strings".to_string(),
            ));
        }
    }

    if !has_null {
        return Err(ParseSchemaError::InvalidSchema(
            "Nullable type array must contain 'null'".to_string(),
        ));
    }

    let inner_type = non_null_type.ok_or_else(|| {
        ParseSchemaError::InvalidSchema(
            "Nullable type array must contain a non-null type".to_string(),
        )
    })?;

    let inner_schema = parse_single_type(schema_obj, inner_type)?;
    Ok(SchemaState::Nullable(Box::new(inner_schema)))
}

fn try_parse_nullable_anyof_oneof(
    schema_array: &Value,
) -> Result<Option<SchemaState>, ParseSchemaError> {
    let array = require_array(schema_array, "anyOf/oneOf")?;

    if array.len() != 2 {
        return Ok(None); // Not a simple nullable pattern
    }

    let mut null_schema = None;
    let mut type_schema = None;

    for item in array {
        let item_obj = require_object(item, "anyOf/oneOf items")?;

        if let Some(type_field) = item_obj.get("type") {
            if let Some(type_str) = type_field.as_str() {
                if type_str == "null" {
                    null_schema = Some(item);
                } else if type_schema.is_none() {
                    type_schema = Some((item_obj, type_str));
                } else {
                    return Ok(None); // Multiple non-null types, not a simple nullable pattern
                }
            } else {
                return Ok(None); // Complex type, not a simple nullable pattern
            }
        } else {
            return Ok(None); // No type field, not a simple nullable pattern
        }
    }

    if let (Some(_), Some((type_obj, type_str))) = (null_schema, type_schema) {
        let inner_schema = parse_single_type(type_obj, type_str)?;
        Ok(Some(SchemaState::Nullable(Box::new(inner_schema))))
    } else {
        Ok(None) // Not a nullable pattern
    }
}

fn parse_string_type(schema_obj: &Map<String, Value>) -> Result<SchemaState, ParseSchemaError> {
    let (min_length, max_length) = parse_string_length_constraints(schema_obj)?;

    if let Some(enum_value) = schema_obj.get("enum") {
        parse_string_enum(enum_value, min_length, max_length)
    } else if let Some(format_value) = schema_obj.get("format") {
        parse_string_with_format(format_value, min_length, max_length)
    } else {
        Ok(SchemaState::String(create_unknown_string_type(
            min_length, max_length,
        )))
    }
}

fn validate_min_max_constraint<T: PartialOrd>(
    min: Option<T>,
    max: Option<T>,
    error_message: &str,
) -> Result<(), ParseSchemaError> {
    if let (Some(min_val), Some(max_val)) = (min.as_ref(), max.as_ref()) {
        if min_val > max_val {
            return Err(ParseSchemaError::ValidationFailed(
                error_message.to_string(),
            ));
        }
    }
    Ok(())
}

fn parse_string_length_constraints(
    schema_obj: &Map<String, Value>,
) -> Result<(Option<usize>, Option<usize>), ParseSchemaError> {
    let min_length = parse_length::<u8>(schema_obj, "minLength")?;
    let max_length = parse_length::<u8>(schema_obj, "maxLength")?;

    validate_min_max_constraint(
        min_length,
        max_length,
        "minLength cannot be greater than maxLength",
    )?;

    Ok((min_length, max_length))
}

fn parse_string_with_format(
    format_value: &Value,
    min_length: Option<usize>,
    max_length: Option<usize>,
) -> Result<SchemaState, ParseSchemaError> {
    let format_str = require_string(format_value, "Format field")?;

    // Draft 2020-12 treats format as an annotation by default. Specialized
    // generators do not store lengths, so prioritize explicit assertions.
    if min_length.unwrap_or(0) > 0 || max_length.is_some() {
        let lengths = min_length.unwrap_or(0)..=max_length.unwrap_or(usize::MAX);
        match format_str {
            "uuid" if lengths.contains(&36) => return Ok(SchemaState::String(StringType::UUID)),
            "date" if lengths.contains(&10) => return Ok(SchemaState::String(StringType::IsoDate)),
            _ => (),
        }
        eprintln!("Warning: generating a length-constrained string without enforcing format");
        return Ok(SchemaState::String(create_unknown_string_type(
            min_length, max_length,
        )));
    }

    match format_str {
        "email" => Ok(SchemaState::String(StringType::Email)),
        "uuid" => Ok(SchemaState::String(StringType::UUID)),
        "date" => Ok(SchemaState::String(StringType::IsoDate)),
        "date-time" => Ok(SchemaState::String(StringType::DateTimeISO8601)),
        "uri" => Ok(SchemaState::String(StringType::Url)),
        "hostname" => Ok(SchemaState::String(StringType::Hostname)),
        _ => {
            // Warn about unsupported format but continue with constraints to avoid breaking parsing
            eprintln!("{}", unsupported_string_format_warning(format_str));
            Ok(SchemaState::String(create_unknown_string_type(
                min_length, max_length,
            )))
        }
    }
}

fn unsupported_string_format_warning(format_str: &str) -> String {
    format!(
        "Warning: Unsupported string format '{}', using basic string type",
        escape_terminal_text(format_str)
    )
}

fn create_unknown_string_type(min_length: Option<usize>, max_length: Option<usize>) -> StringType {
    StringType::Unknown {
        strings_seen: vec![],
        chars_seen: vec![],
        min_length,
        max_length,
    }
}

fn parse_string_enum(
    enum_value: &Value,
    min_length: Option<usize>,
    max_length: Option<usize>,
) -> Result<SchemaState, ParseSchemaError> {
    let enum_array = require_array(enum_value, "Enum field")?;
    let mut variants = std::collections::HashSet::new();

    let lengths = min_length.unwrap_or(0)..=max_length.unwrap_or(usize::MAX);
    for item in enum_array {
        let string_value = require_string(item, "All enum values")?;
        let len = string_value.chars().count();
        if lengths.contains(&len) {
            variants.insert(string_value.to_string());
        }
    }

    let string_type = StringType::try_enum(variants).map_err(|_| {
        let message = if enum_array.is_empty() {
            "enum array cannot be empty"
        } else {
            "no string enum member satisfies the length constraints"
        };
        ParseSchemaError::ValidationFailed(message.to_string())
    })?;

    Ok(SchemaState::String(string_type))
}

#[derive(Clone, Copy)]
enum Side {
    Lower,
    Upper,
}

fn integer_bound(n: &Number, side: Side, exclusive: bool) -> Option<i128> {
    // Keep integer literals exact above 2^53. Use a wider domain until the
    // intersection with i64 so out-of-range bounds cannot saturate to a valid i64.
    let value = match n.as_i128() {
        Some(value) => value,
        None => {
            let x = n.as_f64()?;
            if x.fract() != 0.0 {
                return Some(match side {
                    Side::Lower => x.ceil() as i128,
                    Side::Upper => x.floor() as i128,
                });
            }
            x as i128
        }
    };
    Some(match side {
        Side::Lower if exclusive => value.saturating_add(1),
        Side::Upper if exclusive => value.saturating_sub(1),
        _ => value,
    })
}

fn float_bound(n: &Number, side: Side, exclusive: bool) -> Option<f64> {
    let x = n.as_f64()?;
    // If converting an integer literal already rounded inward, do not
    // skip another float for an exclusive bound. Correct outward rounding.
    let rounded = n
        .as_i128()
        .map_or(std::cmp::Ordering::Equal, |i| (x as i128).cmp(&i));
    Some(match side {
        Side::Lower if rounded.is_lt() || (rounded.is_eq() && exclusive) => x.next_up(),
        Side::Upper if rounded.is_gt() || (rounded.is_eq() && exclusive) => x.next_down(),
        _ => x,
    })
}

fn parse_number_constraints<T: PartialOrd>(
    obj: &Map<String, Value>,
    mut min: T,
    mut max: T,
    bound: fn(&Number, Side, bool) -> Option<T>,
) -> Result<(T, T), ParseSchemaError> {
    for (key, side, exclusive) in [
        ("minimum", Side::Lower, false),
        ("maximum", Side::Upper, false),
        ("exclusiveMinimum", Side::Lower, true),
        ("exclusiveMaximum", Side::Upper, true),
    ] {
        if let Some(value) = obj.get(key) {
            let n = value.as_number().ok_or_else(|| {
                ParseSchemaError::InvalidSchema(format!("{key} must be a number"))
            })?;
            let endpoint = bound(n, side, exclusive).ok_or_else(|| {
                ParseSchemaError::UnsupportedFeature(format!("{key} exceeds numeric precision"))
            })?;
            match side {
                Side::Lower if endpoint > min => min = endpoint,
                Side::Upper if endpoint < max => max = endpoint,
                _ => (),
            }
        }
    }
    if min > max {
        return Err(ParseSchemaError::ValidationFailed(
            "minimum cannot be greater than maximum after applying bounds".to_string(),
        ));
    }
    Ok((min, max))
}

fn parse_number_type(
    schema_obj: &Map<String, Value>,
    is_integer: bool,
) -> Result<SchemaState, ParseSchemaError> {
    if schema_obj.contains_key("multipleOf") {
        return Err(ParseSchemaError::UnsupportedFeature(
            "multipleOf".to_string(),
        ));
    }

    let number = if is_integer {
        let (min, max) = parse_number_constraints(
            schema_obj,
            i128::from(i64::MIN),
            i128::from(i64::MAX),
            integer_bound,
        )?;
        NumberType::Integer {
            min: min as i64,
            max: max as i64,
        }
    } else {
        let (min, max) =
            parse_number_constraints(schema_obj, f64::NEG_INFINITY, f64::INFINITY, float_bound)?;
        if min == f64::INFINITY || max == f64::NEG_INFINITY {
            return Err(ParseSchemaError::ValidationFailed(
                "no finite number satisfies the bounds".to_string(),
            ));
        }
        NumberType::Float { min, max }
    };
    Ok(SchemaState::Number(number))
}

fn parse_object_type(schema_obj: &Map<String, Value>) -> Result<SchemaState, ParseSchemaError> {
    let empty_map = serde_json::Map::new();
    let properties = get_object_field(schema_obj, "properties")?.unwrap_or(&empty_map);

    let required_names = parse_required_field_names(schema_obj)?;
    let (required_fields, optional_fields) = parse_object_properties(properties, &required_names)?;

    warn_about_unsupported_object_features(schema_obj);

    Ok(SchemaState::Object {
        required: required_fields,
        optional: optional_fields,
    })
}

fn parse_required_field_names(
    schema_obj: &Map<String, Value>,
) -> Result<std::collections::HashSet<String>, ParseSchemaError> {
    if let Some(required) = schema_obj.get("required") {
        let arr = require_array(required, "required")?;

        let mut names = std::collections::HashSet::new();
        for item in arr {
            let name = require_string(item, "required field names")?;
            names.insert(name.to_string());
        }
        Ok(names)
    } else {
        Ok(std::collections::HashSet::new())
    }
}

fn parse_object_properties(
    properties: &Map<String, Value>,
    required_names: &std::collections::HashSet<String>,
) -> Result<ObjectProperties, ParseSchemaError> {
    let mut required_fields = std::collections::HashMap::new();
    let mut optional_fields = std::collections::HashMap::new();

    for (property_name, property_schema) in properties {
        let parsed_schema = parse_json_schema(property_schema)?;

        if required_names.contains(property_name) {
            required_fields.insert(property_name.clone(), parsed_schema);
        } else {
            optional_fields.insert(property_name.clone(), parsed_schema);
        }
    }

    Ok((required_fields, optional_fields))
}

fn warn_about_unsupported_object_features(schema_obj: &Map<String, Value>) {
    if let Some(additional_props) = schema_obj.get("additionalProperties") {
        if additional_props.as_bool() == Some(true) {
            eprintln!("Warning: additionalProperties: true not fully supported, allowing any additional properties");
        } else if additional_props.is_object() {
            eprintln!("Warning: additionalProperties schema not supported, ignoring");
        }
    }

    if schema_obj.contains_key("patternProperties") {
        eprintln!("Warning: patternProperties not supported, ignoring");
    }
}

fn parse_array_type(schema_obj: &Map<String, Value>) -> Result<SchemaState, ParseSchemaError> {
    // Parse the items schema
    let items_schema = schema_obj.get("items").ok_or_else(|| {
        ParseSchemaError::InvalidSchema("Array schema must have an 'items' field".to_string())
    })?;

    let parsed_items_schema = parse_json_schema(items_schema)?;

    // Parse array constraints
    let (min_items, max_items) = parse_array_constraints(schema_obj)?;

    // Warn about unsupported array features
    warn_about_unsupported_array_features(schema_obj);

    Ok(SchemaState::Array {
        min_length: min_items,
        max_length: max_items,
        schema: Box::new(parsed_items_schema),
    })
}

fn parse_array_constraints(
    schema_obj: &Map<String, Value>,
) -> Result<(usize, usize), ParseSchemaError> {
    let min_items_opt = parse_length::<Value>(schema_obj, "minItems")?;
    let max_items_opt = parse_length::<Value>(schema_obj, "maxItems")?;

    validate_min_max_constraint(
        min_items_opt,
        max_items_opt,
        "minItems cannot be greater than maxItems",
    )?;

    let min_items = min_items_opt.unwrap_or(0);
    let max_items = max_items_opt.unwrap_or(min_items.max(16));

    Ok((min_items, max_items))
}

fn parse_length<T>(
    schema_obj: &Map<String, Value>,
    field_name: &str,
) -> Result<Option<usize>, ParseSchemaError> {
    let Some(value) = schema_obj.get(field_name) else {
        return Ok(None);
    };
    // JSON Schema also considers 2.0 an integer. Check representability before
    // casting so a large endpoint cannot wrap or saturate on this target.
    let count = value.as_number().and_then(|n| {
        n.as_i128()
            .or_else(|| n.as_f64().filter(|x| x.fract() == 0.0).map(|x| x as i128))
    });
    let length = count.and_then(|n| usize::try_from(n).ok()).ok_or_else(|| {
        ParseSchemaError::InvalidSchema(format!(
            "{field_name} must be a nonnegative integer fitting usize"
        ))
    })?;
    // A Vec<T> cannot address more than isize::MAX bytes, even when
    // the item count itself fits in usize.
    std::alloc::Layout::array::<T>(length).map_err(|_| {
        ParseSchemaError::UnsupportedFeature(format!("{field_name} exceeds collection capacity"))
    })?;
    Ok(Some(length))
}

// Functional validation combinators

fn get_object_field<'a>(
    obj: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a Map<String, Value>>, ParseSchemaError> {
    obj.get(key)
        .map(|v| {
            v.as_object().ok_or_else(|| {
                ParseSchemaError::InvalidSchema(format!("{} must be an object", key))
            })
        })
        .transpose()
}

fn require_array<'a>(value: &'a Value, context: &str) -> Result<&'a Vec<Value>, ParseSchemaError> {
    value
        .as_array()
        .ok_or_else(|| ParseSchemaError::InvalidSchema(format!("{} must be an array", context)))
}

fn require_object<'a>(
    value: &'a Value,
    context: &str,
) -> Result<&'a Map<String, Value>, ParseSchemaError> {
    value
        .as_object()
        .ok_or_else(|| ParseSchemaError::InvalidSchema(format!("{} must be an object", context)))
}

fn require_string<'a>(value: &'a Value, context: &str) -> Result<&'a str, ParseSchemaError> {
    value
        .as_str()
        .ok_or_else(|| ParseSchemaError::InvalidSchema(format!("{} must be a string", context)))
}

fn warn_about_unsupported_array_features(schema_obj: &Map<String, Value>) {
    if schema_obj.contains_key("uniqueItems") {
        eprintln!("Warning: uniqueItems constraint not supported, ignoring");
    }

    if schema_obj.contains_key("contains") {
        eprintln!("Warning: contains keyword not supported, ignoring");
    }

    if schema_obj.contains_key("additionalItems") {
        eprintln!("Warning: additionalItems not supported, ignoring");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{NumberType, StringType};
    use serde_json::json;

    // Test utilities
    fn assert_string_parsing_success(result: Result<SchemaState, ParseSchemaError>) {
        match result {
            Ok(SchemaState::String(_)) => {}
            _ => panic!("Expected string schema to parse successfully"),
        }
    }

    fn assert_number_parsing_success(result: Result<SchemaState, ParseSchemaError>) {
        match result {
            Ok(SchemaState::Number(_)) => {}
            _ => panic!("Expected number schema to parse successfully"),
        }
    }

    fn assert_boolean_parsing_success(result: Result<SchemaState, ParseSchemaError>) {
        match result {
            Ok(SchemaState::Boolean) => {}
            _ => panic!("Expected boolean schema to parse successfully"),
        }
    }

    fn assert_null_parsing_success(result: Result<SchemaState, ParseSchemaError>) {
        match result {
            Ok(SchemaState::Null) => {}
            _ => panic!("Expected null schema to parse successfully"),
        }
    }

    fn assert_string_format(
        result: Result<SchemaState, ParseSchemaError>,
        expected_format: StringType,
    ) {
        match result {
            Ok(SchemaState::String(actual_format)) => {
                assert_eq!(
                    std::mem::discriminant(&actual_format),
                    std::mem::discriminant(&expected_format)
                );
            }
            _ => panic!("Expected string schema with specific format"),
        }
    }

    fn assert_string_constraints(
        result: Result<SchemaState, ParseSchemaError>,
        min_length: Option<usize>,
        max_length: Option<usize>,
    ) {
        match result {
            Ok(SchemaState::String(StringType::Unknown {
                min_length: actual_min,
                max_length: actual_max,
                ..
            })) => {
                assert_eq!(actual_min, min_length, "Min length mismatch");
                assert_eq!(actual_max, max_length, "Max length mismatch");
            }
            _ => panic!("Expected string schema with Unknown type and constraints"),
        }
    }

    fn assert_float_constraints(result: Result<SchemaState, ParseSchemaError>, min: f64, max: f64) {
        match result {
            Ok(SchemaState::Number(NumberType::Float {
                min: actual_min,
                max: actual_max,
            })) => {
                assert_eq!(actual_min, min, "Min value mismatch");
                assert_eq!(actual_max, max, "Max value mismatch");
            }
            _ => panic!("Expected float number schema with constraints"),
        }
    }

    fn assert_integer_constraints(
        result: Result<SchemaState, ParseSchemaError>,
        min: i64,
        max: i64,
    ) {
        match result {
            Ok(SchemaState::Number(NumberType::Integer {
                min: actual_min,
                max: actual_max,
            })) => {
                assert_eq!(actual_min, min, "Min value mismatch");
                assert_eq!(actual_max, max, "Max value mismatch");
            }
            _ => panic!("Expected integer number schema with constraints"),
        }
    }

    #[test]
    fn unsupported_format_warning_escapes_terminal_controls() {
        assert_eq!(
            unsupported_string_format_warning("custom\n\u{001b}]0;title\u{0007}"),
            "Warning: Unsupported string format 'custom\\n\\u{1b}]0;title\\u{7}', using basic string type"
        );
    }

    mod string_parsing {
        use super::*;

        #[test]
        fn parse_basic_schema() {
            let schema = json!({"type": "string"});
            let result = parse_json_schema(&schema);
            assert_string_parsing_success(result);
        }

        #[test]
        fn parse_with_email_format() {
            let schema = json!({"type": "string", "format": "email"});
            let result = parse_json_schema(&schema);
            assert_string_format(result, StringType::Email);
        }

        #[test]
        fn parse_with_uuid_format() {
            let schema = json!({"type": "string", "format": "uuid"});
            let result = parse_json_schema(&schema);
            assert_string_format(result, StringType::UUID);
        }

        #[test]
        fn parse_with_date_format() {
            let schema = json!({"type": "string", "format": "date"});
            let result = parse_json_schema(&schema);
            assert_string_format(result, StringType::IsoDate);
        }

        #[test]
        fn parse_with_unsupported_format() {
            let schema = json!({"type": "string", "format": "unsupported-format"});
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::String(StringType::Unknown { .. })) => {}
                _ => panic!("Expected unsupported format to fall back to Unknown string type"),
            }
        }

        #[test]
        fn parse_with_length_constraints() {
            let schema = json!({"type": "string", "minLength": 5, "maxLength": 20});
            let result = parse_json_schema(&schema);
            assert_string_constraints(result, Some(5), Some(20));
        }

        #[test]
        fn parse_with_min_length_only() {
            let schema = json!({"type": "string", "minLength": 10});
            let result = parse_json_schema(&schema);
            assert_string_constraints(result, Some(10), None);
        }

        #[test]
        fn parse_with_max_length_only() {
            let schema = json!({"type": "string", "maxLength": 50});
            let result = parse_json_schema(&schema);
            assert_string_constraints(result, None, Some(50));
        }

        #[test]
        fn parse_enum_schema() {
            let schema = json!({"type": "string", "enum": ["foo", "bar", "baz"]});
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::String(StringType::Enum { variants })) => {
                    assert_eq!(variants.len(), 3);
                    assert!(variants.contains("foo"));
                    assert!(variants.contains("bar"));
                    assert!(variants.contains("baz"));
                }
                _ => panic!("Expected string enum schema to parse to StringType::Enum"),
            }
        }

        #[test]
        fn parse_empty_enum() {
            let schema = json!({"type": "string", "enum": []});
            let result = parse_json_schema(&schema);
            assert!(result.is_err());
            if let Err(err) = result {
                assert!(err.to_string().contains("enum array cannot be empty"));
            }
        }
    }

    mod number_parsing {
        use super::*;

        #[test]
        fn parse_basic_number_schema() {
            let schema = json!({"type": "number"});
            let result = parse_json_schema(&schema);
            assert_number_parsing_success(result);
        }

        #[test]
        fn parse_basic_integer_schema() {
            let schema = json!({"type": "integer"});
            let result = parse_json_schema(&schema);
            assert_number_parsing_success(result);
        }

        #[test]
        fn parse_number_with_constraints() {
            let schema = json!({"type": "number", "minimum": 1.5, "maximum": 99.9});
            let result = parse_json_schema(&schema);
            assert_float_constraints(result, 1.5, 99.9);
        }

        #[test]
        fn parse_integer_with_constraints() {
            let schema = json!({"type": "integer", "minimum": 0, "maximum": 100});
            let result = parse_json_schema(&schema);
            assert_integer_constraints(result, 0, 100);
        }

        #[test]
        fn parse_number_without_constraints() {
            let schema = json!({"type": "number"});
            let result = parse_json_schema(&schema);
            assert_float_constraints(result, f64::NEG_INFINITY, f64::INFINITY);
        }

        #[test]
        fn parse_integer_without_constraints() {
            let schema = json!({"type": "integer"});
            let result = parse_json_schema(&schema);
            assert_integer_constraints(result, i64::MIN, i64::MAX);
        }

        #[test]
        fn parse_number_with_unsupported_constraints() {
            let schema = json!({"type": "number", "minimum": 5.0, "exclusiveMaximum": 10.0, "multipleOf": 2.5});
            let result = parse_json_schema(&schema);
            assert!(matches!(
                result,
                Err(ParseSchemaError::UnsupportedFeature(_))
            ));
        }

        #[test]
        fn parse_number_with_exclusive_minimum() {
            let schema = json!({"type": "number", "exclusiveMinimum": 1.5});
            let result = parse_json_schema(&schema);
            assert_float_constraints(result, 1.5_f64.next_up(), f64::INFINITY);
        }

        #[test]
        fn parse_number_with_exclusive_maximum() {
            let schema = json!({"type": "number", "exclusiveMaximum": 99.9});
            let result = parse_json_schema(&schema);
            assert_float_constraints(result, f64::NEG_INFINITY, 99.9_f64.next_down());
        }

        #[test]
        fn parse_number_with_exclusive_bounds() {
            let schema =
                json!({"type": "number", "exclusiveMinimum": 0.0, "exclusiveMaximum": 100.0});
            let result = parse_json_schema(&schema);
            assert_float_constraints(result, 0.0_f64.next_up(), 100.0_f64.next_down());
        }

        #[test]
        fn parse_integer_with_exclusive_bounds() {
            let schema = json!({"type": "integer", "exclusiveMinimum": 5, "exclusiveMaximum": 20});
            let result = parse_json_schema(&schema);
            assert_integer_constraints(result, 6, 19);
        }

        #[test]
        fn parse_number_with_both_minimum_and_exclusive_minimum() {
            let schema = json!({"type": "number", "minimum": 5.0, "exclusiveMinimum": 10.0});
            let result = parse_json_schema(&schema);
            assert_float_constraints(result, 10.0_f64.next_up(), f64::INFINITY);
        }

        #[test]
        fn parse_number_with_both_maximum_and_exclusive_maximum() {
            let schema = json!({"type": "number", "maximum": 100.0, "exclusiveMaximum": 50.0});
            let result = parse_json_schema(&schema);
            assert_float_constraints(result, f64::NEG_INFINITY, 50.0_f64.next_down());
        }

        #[test]
        fn parse_number_with_extreme_exclusive_maximum() {
            let schema = json!({"type": "number", "exclusiveMaximum": f64::MAX});
            let result = parse_json_schema(&schema);
            // Should parse successfully without crashing
            assert_float_constraints(result, f64::NEG_INFINITY, f64::MAX.next_down());
        }

        #[test]
        fn parse_number_with_extreme_exclusive_minimum() {
            let schema = json!({"type": "number", "exclusiveMinimum": f64::MIN});
            let result = parse_json_schema(&schema);
            // Should parse successfully without crashing
            assert_float_constraints(result, f64::MIN.next_up(), f64::INFINITY);
        }

        #[test]
        fn parse_integer_with_extreme_exclusive_maximum() {
            let schema = json!({"type": "integer", "exclusiveMaximum": i64::MAX});
            let result = parse_json_schema(&schema);
            // Should parse successfully without crashing
            assert_integer_constraints(result, i64::MIN, i64::MAX - 1);
        }

        #[test]
        fn parse_integer_with_extreme_exclusive_minimum() {
            let schema = json!({"type": "integer", "exclusiveMinimum": i64::MIN});
            let result = parse_json_schema(&schema);
            // Should parse successfully without crashing
            assert_integer_constraints(result, i64::MIN + 1, i64::MAX);
        }
    }

    mod basic_types {
        use super::*;

        #[test]
        fn parse_boolean_schema() {
            let schema = json!({"type": "boolean"});
            let result = parse_json_schema(&schema);
            assert_boolean_parsing_success(result);
        }

        #[test]
        fn parse_null_schema() {
            let schema = json!({"type": "null"});
            let result = parse_json_schema(&schema);
            assert_null_parsing_success(result);
        }
    }

    mod complex_types {
        use super::*;

        #[test]
        fn parse_basic_object_schema() {
            let schema = json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "age": {"type": "integer"}
                },
                "required": ["name"]
            });
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Object { required, optional }) => {
                    assert!(required.contains_key("name"));
                    assert!(matches!(required.get("name"), Some(SchemaState::String(_))));
                    assert!(optional.contains_key("age"));
                    assert!(matches!(optional.get("age"), Some(SchemaState::Number(_))));
                }
                _ => panic!("Expected object schema to parse to SchemaState::Object"),
            }
        }

        #[test]
        fn parse_nested_object_schema() {
            let schema = json!({
                "type": "object",
                "properties": {
                    "user": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "integer"},
                            "email": {"type": "string", "format": "email"}
                        },
                        "required": ["id"]
                    },
                    "active": {"type": "boolean"}
                },
                "required": ["user"]
            });
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Object { required, optional }) => {
                    assert!(required.contains_key("user"));
                    match required.get("user") {
                        Some(SchemaState::Object {
                            required: user_required,
                            optional: user_optional,
                        }) => {
                            assert!(user_required.contains_key("id"));
                            assert!(matches!(
                                user_required.get("id"),
                                Some(SchemaState::Number(_))
                            ));
                            assert!(user_optional.contains_key("email"));
                            assert!(matches!(
                                user_optional.get("email"),
                                Some(SchemaState::String(_))
                            ));
                        }
                        _ => panic!("Expected user field to be an object"),
                    }
                    assert!(optional.contains_key("active"));
                    assert!(matches!(optional.get("active"), Some(SchemaState::Boolean)));
                }
                _ => panic!("Expected nested object schema to parse to SchemaState::Object"),
            }
        }

        #[test]
        fn parse_basic_array_schema() {
            let schema = json!({
                "type": "array",
                "items": {"type": "string"},
                "minItems": 1,
                "maxItems": 10
            });
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Array {
                    min_length,
                    max_length,
                    schema: item_schema,
                }) => {
                    assert_eq!(min_length, 1);
                    assert_eq!(max_length, 10);
                    assert!(matches!(item_schema.as_ref(), SchemaState::String(_)));
                }
                _ => panic!("Expected array schema to parse to SchemaState::Array"),
            }
        }

        #[test]
        fn parse_array_without_constraints() {
            let schema = json!({
                "type": "array",
                "items": {"type": "integer"}
            });
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Array {
                    min_length,
                    max_length,
                    schema: item_schema,
                }) => {
                    assert_eq!(min_length, 0);
                    assert_eq!(max_length, 16);
                    assert!(matches!(item_schema.as_ref(), SchemaState::Number(_)));
                }
                _ => panic!("Expected array without constraints to parse with default bounds"),
            }
        }

        #[test]
        fn parse_nested_array_schema() {
            let schema = json!({
                "type": "array",
                "items": {
                    "type": "array",
                    "items": {"type": "string", "format": "email"},
                    "minItems": 2,
                    "maxItems": 5
                },
                "minItems": 1,
                "maxItems": 3
            });
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Array {
                    min_length,
                    max_length,
                    schema: item_schema,
                }) => {
                    assert_eq!(min_length, 1);
                    assert_eq!(max_length, 3);
                    match item_schema.as_ref() {
                        SchemaState::Array {
                            min_length: inner_min,
                            max_length: inner_max,
                            schema: inner_schema,
                        } => {
                            assert_eq!(*inner_min, 2);
                            assert_eq!(*inner_max, 5);
                            assert!(matches!(inner_schema.as_ref(), SchemaState::String(_)));
                        }
                        _ => panic!("Expected nested array structure"),
                    }
                }
                _ => panic!("Expected nested array schema to parse to SchemaState::Array"),
            }
        }

        #[test]
        fn parse_array_of_objects() {
            let schema = json!({
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {"type": "integer"},
                        "name": {"type": "string"}
                    },
                    "required": ["id"]
                }
            });
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Array {
                    schema: item_schema,
                    ..
                }) => match item_schema.as_ref() {
                    SchemaState::Object { required, optional } => {
                        assert!(required.contains_key("id"));
                        assert!(optional.contains_key("name"));
                    }
                    _ => panic!("Expected array items to be objects"),
                },
                _ => panic!("Expected array of objects to parse correctly"),
            }
        }
    }

    mod nullable_types {
        use super::*;

        #[test]
        fn parse_nullable_string() {
            let schema = json!({"type": ["string", "null"]});
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Nullable(inner)) => match inner.as_ref() {
                    SchemaState::String(_) => {}
                    _ => panic!("Expected nullable string to contain string type"),
                },
                _ => panic!("Expected nullable string to parse as SchemaState::Nullable"),
            }
        }

        #[test]
        fn parse_nullable_integer() {
            let schema = json!({"type": ["integer", "null"]});
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Nullable(inner)) => match inner.as_ref() {
                    SchemaState::Number(NumberType::Integer { .. }) => {}
                    _ => panic!("Expected nullable integer to contain integer type"),
                },
                _ => panic!("Expected nullable integer to parse as SchemaState::Nullable"),
            }
        }

        #[test]
        fn parse_nullable_array() {
            let schema = json!({
                "type": ["array", "null"],
                "items": {"type": "string"}
            });
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Nullable(inner)) => match inner.as_ref() {
                    SchemaState::Array { .. } => {}
                    _ => panic!("Expected nullable array to contain array type"),
                },
                _ => panic!("Expected nullable array to parse as SchemaState::Nullable"),
            }
        }

        #[test]
        fn parse_nullable_object() {
            let schema = json!({
                "type": ["object", "null"],
                "properties": {"name": {"type": "string"}}
            });
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Nullable(inner)) => match inner.as_ref() {
                    SchemaState::Object { .. } => {}
                    _ => panic!("Expected nullable object to contain object type"),
                },
                _ => panic!("Expected nullable object to parse as SchemaState::Nullable"),
            }
        }

        #[test]
        fn parse_nullable_reversed_order() {
            let schema = json!({"type": ["null", "string"]});
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Nullable(inner)) => match inner.as_ref() {
                    SchemaState::String(_) => {}
                    _ => panic!("Expected nullable string to contain string type"),
                },
                _ => panic!("Expected nullable string to parse as SchemaState::Nullable"),
            }
        }

        #[test]
        fn parse_nullable_anyof_pattern() {
            let schema = json!({
                "anyOf": [
                    {"type": "string"},
                    {"type": "null"}
                ]
            });
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Nullable(inner)) => match inner.as_ref() {
                    SchemaState::String(_) => {}
                    _ => panic!("Expected nullable string via anyOf to contain string type"),
                },
                _ => panic!("Expected anyOf nullable pattern to parse as SchemaState::Nullable"),
            }
        }

        #[test]
        fn parse_nullable_oneof_pattern() {
            let schema = json!({
                "oneOf": [
                    {"type": "string"},
                    {"type": "null"}
                ]
            });
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Nullable(inner)) => match inner.as_ref() {
                    SchemaState::String(_) => {}
                    _ => panic!("Expected nullable string via oneOf to contain string type"),
                },
                _ => panic!("Expected oneOf nullable pattern to parse as SchemaState::Nullable"),
            }
        }

        #[test]
        fn parse_nullable_anyof_with_constraints() {
            let schema = json!({
                "anyOf": [
                    {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100
                    },
                    {"type": "null"}
                ]
            });
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Nullable(inner)) => match inner.as_ref() {
                    SchemaState::Number(NumberType::Integer { min, max }) => {
                        assert_eq!(*min, 1);
                        assert_eq!(*max, 100);
                    }
                    _ => panic!("Expected nullable integer with constraints"),
                },
                _ => panic!("Expected anyOf nullable integer with constraints to parse correctly"),
            }
        }

        #[test]
        fn parse_nullable_oneof_reversed_order() {
            let schema = json!({
                "oneOf": [
                    {"type": "null"},
                    {"type": "boolean"}
                ]
            });
            let result = parse_json_schema(&schema);
            match result {
                Ok(SchemaState::Nullable(inner)) => match inner.as_ref() {
                    SchemaState::Boolean => {}
                    _ => panic!("Expected nullable boolean"),
                },
                _ => panic!("Expected oneOf nullable boolean to parse correctly"),
            }
        }
    }

    mod error_handling {
        use super::*;

        #[test]
        fn unsupported_type_error_escapes_terminal_controls() {
            let schema = json!({"type": "forged\n\u{001b}[31m\u{009b}31m"});
            let error = parse_json_schema(&schema).unwrap_err();

            assert_eq!(
                error.to_string(),
                "Unsupported JSON Schema feature: Type 'forged\\n\\u{1b}[31m\\u{9b}31m' not supported yet"
            );
        }

        #[test]
        fn object_with_invalid_properties_field() {
            let schema = json!({"type": "object", "properties": "not_an_object"});
            let result = parse_json_schema(&schema);
            assert!(result.is_err());
            if let Err(err) = result {
                assert!(err.to_string().contains("properties must be an object"));
            }
        }

        #[test]
        fn object_with_invalid_required_field() {
            let schema = json!({"type": "object", "required": "not_an_array"});
            let result = parse_json_schema(&schema);
            assert!(result.is_err());
            if let Err(err) = result {
                assert!(err.to_string().contains("required must be an array"));
            }
        }

        #[test]
        fn string_with_invalid_length_constraints() {
            let schema = json!({"type": "string", "minLength": 10, "maxLength": 5});
            let result = parse_json_schema(&schema);
            assert!(result.is_err());
            if let Err(err) = result {
                assert!(err
                    .to_string()
                    .contains("minLength cannot be greater than maxLength"));
            }
        }

        #[test]
        fn integer_with_invalid_range_constraints() {
            let schema = json!({"type": "integer", "minimum": 100, "maximum": 50});
            let result = parse_json_schema(&schema);
            assert!(result.is_err());
            if let Err(err) = result {
                assert!(err
                    .to_string()
                    .contains("minimum cannot be greater than maximum"));
            }
        }

        #[test]
        fn number_with_invalid_range_constraints() {
            let schema = json!({"type": "number", "minimum": 10.5, "maximum": 5.2});
            let result = parse_json_schema(&schema);
            assert!(result.is_err());
            if let Err(err) = result {
                assert!(err
                    .to_string()
                    .contains("minimum cannot be greater than maximum"));
            }
        }

        #[test]
        fn string_with_empty_enum() {
            let schema = json!({"type": "string", "enum": []});
            let result = parse_json_schema(&schema);
            assert!(result.is_err());
            if let Err(err) = result {
                assert!(err.to_string().contains("enum array cannot be empty"));
            }
        }

        #[test]
        fn array_with_invalid_item_constraints() {
            let schema = json!({
                "type": "array",
                "items": {"type": "string"},
                "minItems": 5,
                "maxItems": 2
            });
            let result = parse_json_schema(&schema);
            assert!(result.is_err());
            if let Err(err) = result {
                assert!(err
                    .to_string()
                    .contains("minItems cannot be greater than maxItems"));
            }
        }
    }
}
