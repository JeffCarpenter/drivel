use drivel::{parse_json_schema, produce, try_produce, NumberType, SchemaState};
use proptest::prelude::*;
use serde_json::{json, Value};

// Validate the serialized output against the original document. Drivel's schema
// exporter omits bounds, so round-tripping the schema would hide violations.
fn check(document: Value) {
    let oracle = jsonschema::draft202012::new(&document).unwrap();
    let schema = parse_json_schema(&document).unwrap_or_else(|err| panic!("{document}: {err}"));
    for value in [try_produce(&schema, 1).unwrap(), produce(&schema, 1)] {
        let output: Value = serde_json::from_str(&value.to_string()).unwrap();
        if let Err(err) = oracle.validate(&output) {
            panic!("{document} generated {output}: {err}");
        }
    }
}

#[test]
fn string_minimum_above_default() {
    check(json!({"type":"string", "minLength":40}));
}

#[test]
fn array_minimum_above_default() {
    check(json!({"type":"array", "minItems":20, "items":{"type":"boolean"}}));
}

#[test]
fn singleton_and_extreme_float_ranges() {
    for (lo, hi) in [
        (3.5, 3.5),
        (f64::MIN, f64::MAX),
        (0.0, f64::MAX),
        (1e100, 1e200),
        (-1e200, -1e100),
        (1.0, 1.0_f64.next_up()),
        (0.0, 0.0_f64.next_up()),
    ] {
        check(json!({"type":"number", "minimum":lo, "maximum":hi}));
    }
    for bound in [1e12, 1e100, f64::MAX] {
        check(json!({"type":"number", "minimum":bound}));
        check(json!({"type":"number", "maximum":-bound}));
    }
}

#[test]
fn integer_endpoints_are_exact() {
    for n in [
        i64::MIN,
        i64::MIN + 1,
        -9007199254740993,
        9007199254740993,
        i64::MAX - 1,
        i64::MAX,
    ] {
        check(json!({"type":"integer", "minimum":n, "maximum":n}));
    }
    check(json!({"type":"integer","minimum":0.1,"maximum":1.5}));
    check(json!({"type":"integer","minimum":-1.5,"maximum":-0.1}));
    check(json!({"type":"integer","minimum":i64::MAX,"maximum":u64::MAX}));
}

#[test]
fn reject_empty_or_unrepresentable_intervals() {
    for document in [
        json!({"type":"integer","minimum":0.1,"maximum":0.9}),
        json!({"type":"integer","minimum":0,"exclusiveMaximum":0}),
        json!({"type":"integer","exclusiveMinimum":-1,"exclusiveMaximum":0}),
        json!({"type":"integer","exclusiveMinimum":i64::MAX}),
        json!({"type":"integer","exclusiveMaximum":i64::MIN}),
        json!({"type":"integer","minimum":u64::MAX}),
        json!({"type":"number","exclusiveMinimum":f64::MAX}),
        json!({"type":"number","exclusiveMaximum":f64::MIN}),
        json!({"type":"number","exclusiveMinimum":1,"exclusiveMaximum":1.0_f64.next_up()}),
    ] {
        assert!(parse_json_schema(&document).is_err(), "{document}");
    }
}

proptest! {
    #[test]
    fn nested_lengths(
        min_len in proptest::option::of(0usize..80),
        max_len in proptest::option::of(0usize..80),
        min_items in proptest::option::of(0usize..40),
        max_items in proptest::option::of(0usize..40),
    ) {
        let mut string = json!({"type":"string"});
        let mut array = json!({"type":"array"});
        if let Some(n) = min_len { string["minLength"] = json!(n); }
        if let Some(n) = max_len { string["maxLength"] = json!(n); }
        if let Some(n) = min_items { array["minItems"] = json!(n); }
        if let Some(n) = max_items { array["maxItems"] = json!(n); }
        array["items"] = string;
        let doc = json!({"type":"object","properties":{"xs":array},"required":["xs"]});
        if min_len.zip(max_len).is_some_and(|(a,b)| a > b)
            || min_items.zip(max_items).is_some_and(|(a,b)| a > b)
        {
            prop_assert!(parse_json_schema(&doc).is_err());
        } else {
            check(doc);
        }
    }

    #[test]
    fn integer_rounding(a in -400i32..400, b in -400i32..400, open_min: bool, open_max: bool) {
        let lo = a.min(b);
        let hi = a.max(b);
        let mut doc = json!({"type":"integer"});
        doc[if open_min {"exclusiveMinimum"} else {"minimum"}] = json!(lo as f64 / 4.0);
        doc[if open_max {"exclusiveMaximum"} else {"maximum"}] = json!(hi as f64 / 4.0);

        // Enumerate admissible integers in quarter units independently of float rounding.
        let mut allowed = (-100..=100).filter(|n| {
            4*n >= lo + i32::from(open_min) && 4*n <= hi - i32::from(open_max)
        });
        if let Some(first) = allowed.next() {
            let last = allowed.next_back().unwrap_or(first);
            prop_assert_eq!(parse_json_schema(&doc).unwrap(),
                SchemaState::Number(NumberType::Integer { min: first.into(), max: last.into() }));
            check(doc);
        } else {
            prop_assert!(parse_json_schema(&doc).is_err());
        }
    }

    #[test]
    fn finite_float_ranges(
        a in any::<f64>(), b in any::<f64>(), mode in 0..3u8,
        open_min: bool, open_max: bool,
    ) {
        prop_assume!(a.is_finite() && b.is_finite());
        let mut doc = json!({"type":"number"});
        let lo = a.min(b);
        let hi = a.max(b);
        if mode != 0 {
            doc[if open_min { "exclusiveMinimum" } else { "minimum" }] = json!(lo);
        }
        if mode != 1 {
            doc[if open_max { "exclusiveMaximum" } else { "maximum" }] = json!(hi);
        }
        // Reserve at least one interior representable value for open intervals.
        prop_assume!(lo.next_up() < hi);
        check(doc);
    }
}

#[test]
fn enum_lengths_count_characters() {
    let doc = json!({"type":"string","minLength":1,"maxLength":1,"enum":["","😀","ab"]});
    let schema = parse_json_schema(&doc).unwrap();
    assert_eq!(try_produce(&schema, 1).unwrap(), json!("😀"));
    check(doc);
    assert!(parse_json_schema(&json!({"type":"string","minLength":2,"enum":["😀"]})).is_err());
}

#[test]
fn tight_exclusive_ranges() {
    check(json!({"type":"number","exclusiveMinimum":1.0,"maximum":1.0_f64.next_up()}));
    check(json!({"type":"number","minimum":(-1.0_f64).next_down(),"exclusiveMaximum":-1.0}));
    check(json!({"type":"number","minimum":9007199254740993_i64,"maximum":9007199254740994_i64}));
    check(json!({"type":"number","minimum":9007199254740994_i64,"maximum":9007199254740995_i64}));
    check(
        json!({"type":"integer","minimum":5,"exclusiveMinimum":2,"maximum":8,"exclusiveMaximum":6}),
    );
    check(json!({"type":"integer","minimum":-1e300,"maximum":1e300}));
}

#[test]
fn lengths_at_zero_and_default_edges() {
    for n in [0, 15, 16, 17, 31, 32, 33] {
        check(json!({"type":"string","minLength":n}));
        check(json!({"type":"array","minItems":n,"items":{"type":"null"}}));
        check(json!({"type":"string","minLength":n,"maxLength":n}));
        check(json!({"type":"array","minItems":n,"maxItems":n,"items":{"type":"null"}}));
    }
}

#[test]
fn string_lengths_survive_inference_and_format_annotations() {
    let schema = drivel::infer_schema(
        json!("😀é"),
        &drivel::InferenceOptions {
            enum_inference: None,
        },
    );
    assert_eq!(produce(&schema, 1).as_str().unwrap().chars().count(), 2);
    check(json!({"type":"string","format":"email","minLength":40,"maxLength":40}));
    check(json!({"type":"string","format":"uuid","maxLength":0}));
}

#[test]
fn length_keywords_require_nonnegative_integers() {
    check(json!({"type":"string","minLength":40.0}));
    check(json!({"type":"array","maxItems":0.0,"items":{"type":"null"}}));
    for bad in [
        json!(-1),
        json!(1.5),
        json!(1e100),
        json!(usize::MAX),
        json!("2"),
    ] {
        assert!(parse_json_schema(&json!({"type":"string","minLength":bad})).is_err());
        assert!(
            parse_json_schema(&json!({"type":"array","items":{"type":"null"},"maxItems":bad}))
                .is_err()
        );
    }
}

#[test]
fn invalid_bounds_fail_even_in_optional_or_nullable_fields() {
    for bad in [
        json!({"type":"integer","minimum":0.1,"maximum":0.9}),
        json!({"type":"number","minimum":"1"}),
        json!({"type":"number","exclusiveMaximum":false}),
        json!({"type":"number","multipleOf":0.25}),
        json!({"type":"array","minItems":20,"maxItems":16,"items":{"type":"null"}}),
    ] {
        let doc = json!({"type":"object","properties":{"x":{"anyOf":[bad,{"type":"null"}]}}});
        assert!(parse_json_schema(&doc).is_err(), "{doc}");
    }
}
