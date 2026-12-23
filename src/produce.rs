use chrono::{DateTime, NaiveDate, SubsecRound, Utc};
use fake::{
    faker::{
        company::en::Buzzword,
        internet::en::{DomainSuffix, FreeEmail},
        lorem::en::Word,
    },
    Fake, Faker,
};
use rand::{random, thread_rng, Rng};
use rayon::prelude::*;
use serde_json::Number;

use crate::{NumberType, SchemaState, StringType};

fn json_number_from_i128(value: i128) -> Option<Number> {
    if value < 0 {
        i64::try_from(value).ok().map(Number::from)
    } else {
        u64::try_from(value).ok().map(Number::from)
    }
}

fn integer_in_range<R: Rng + ?Sized>(rng: &mut R, min: i128, max: i128) -> Option<i128> {
    if min < i128::from(i64::MIN) || max > i128::from(u64::MAX) {
        return None;
    }
    if min < max {
        Some(rng.gen_range(min..=max))
    } else if min == max {
        Some(min)
    } else {
        None
    }
}

fn finite_float_in_range<R: Rng + ?Sized>(rng: &mut R, min: f64, max: f64) -> Option<f64> {
    if min.is_nan() || max.is_nan() || min > max {
        return None;
    }
    if min == max {
        return min.is_finite().then_some(min);
    }

    let value = match (min.is_finite(), max.is_finite()) {
        (true, true) if min >= 0.0 => min + (max - min) * rng.gen::<f64>(),
        (true, true) if max <= 0.0 => max - (max - min) * rng.gen::<f64>(),
        (true, true) if rng.gen::<bool>() => min * rng.gen::<f64>(),
        (true, true) => max * rng.gen::<f64>(),
        (false, true) if min == f64::NEG_INFINITY => max,
        (true, false) if max == f64::INFINITY => min,
        (false, false) if min == f64::NEG_INFINITY && max == f64::INFINITY => 0.0,
        _ => return None,
    };

    (value.is_finite() && value >= min && value <= max).then_some(value)
}

fn produce_inner(schema: &SchemaState, repeat_n: usize, current_depth: usize) -> serde_json::Value {
    match schema {
        SchemaState::Initial | SchemaState::Null => serde_json::Value::Null,
        SchemaState::Nullable(inner) => {
            let should_return_null: bool = random();
            if should_return_null {
                serde_json::Value::Null
            } else {
                produce_inner(inner, repeat_n, current_depth + 1)
            }
        }
        SchemaState::String(string_type) => {
            let value = match string_type {
                StringType::IsoDate => {
                    let date: NaiveDate = Faker.fake();
                    date.to_string()
                }
                StringType::DateTimeISO8601 => {
                    let date_time: DateTime<Utc> = Faker.fake();
                    let date_time = date_time.round_subsecs(3);
                    date_time.to_rfc3339()
                }
                StringType::DateTimeRFC2822 => {
                    let date_time: DateTime<Utc> = Faker.fake();
                    let date_time = date_time.round_subsecs(3);
                    date_time.to_rfc2822()
                }
                StringType::UUID => {
                    let uuid = uuid::Uuid::new_v4();
                    uuid.to_string()
                }
                StringType::Email => FreeEmail().fake(),
                StringType::Hostname => {
                    let name: String = Buzzword().fake();
                    let suffix: String = DomainSuffix().fake();
                    format!("{}.{}", name.to_lowercase(), suffix)
                }
                StringType::Url => {
                    let host: String = Buzzword().fake();
                    let suffix: String = DomainSuffix().fake();
                    let path: String = Word().fake();
                    format!(
                        "https://{}.{}/{}",
                        host.to_lowercase(),
                        suffix,
                        path.to_lowercase()
                    )
                }
                StringType::Unknown {
                    chars_seen,
                    min_length,
                    max_length,
                    ..
                } => {
                    let min = min_length.unwrap_or(0);
                    let max = max_length.unwrap_or(32);
                    let take_n = if min != max {
                        thread_rng().gen_range(min..=max)
                    } else {
                        min
                    };

                    if chars_seen.is_empty() {
                        // we have no data at all to go by; generate a totally random string
                        take_n.fake()
                    } else {
                        // otherwise we use the fact that we have collected all characters seen
                        // to generate a random string with a similar character distribution to the
                        // input data.
                        (0..take_n)
                            .map(|_| {
                                let idx = thread_rng().gen_range(0..chars_seen.len());
                                chars_seen[idx]
                            })
                            .collect()
                    }
                }
                StringType::Enum { variants } => {
                    let variants_vec = variants.iter().cloned().collect::<Vec<_>>();
                    let idx = thread_rng().gen_range(0..variants_vec.len());
                    variants_vec[idx].clone()
                }
            };
            serde_json::Value::String(value)
        }
        SchemaState::Number(number_type) => match *number_type {
            NumberType::Integer { min, max } => {
                let Some(value) = integer_in_range(&mut thread_rng(), min, max) else {
                    return serde_json::Value::Null;
                };
                json_number_from_i128(value)
                    .map(serde_json::Value::Number)
                    .unwrap_or(serde_json::Value::Null)
            }
            NumberType::Float { min, max } => finite_float_in_range(&mut thread_rng(), min, max)
                .and_then(Number::from_f64)
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null),
        },
        SchemaState::Boolean => serde_json::Value::Bool(random()),
        SchemaState::Array {
            min_length,
            max_length,
            schema,
        } => {
            if schema.as_ref() == &SchemaState::Indefinite
                || schema.as_ref() == &SchemaState::Initial
            {
                return serde_json::Value::Array(vec![]);
            }

            let n_elements = if current_depth == 0 && repeat_n > 1 {
                // if we are dealing with an array at the root and user requested multiple repetitions,
                // we produce the requested `n` elements
                repeat_n
            } else if min_length != max_length {
                thread_rng().gen_range(*min_length..=*max_length)
            } else {
                *min_length
            };

            let data: Vec<_> = (0..n_elements)
                .into_par_iter()
                .map(|_| produce_inner(schema, repeat_n, current_depth + 1))
                .collect();
            serde_json::Value::Array(data)
        }
        SchemaState::Object { required, optional } => {
            let mut map = serde_json::Map::new();
            for (k, v) in required.iter() {
                let value = produce_inner(v, repeat_n, current_depth + 1);
                map.insert(k.clone(), value);
            }
            for (k, v) in optional.iter() {
                let should_include: bool = random();
                if should_include {
                    let value = produce_inner(v, repeat_n, current_depth + 1);
                    map.insert(k.clone(), value);
                }
            }
            serde_json::Value::Object(map)
        }
        SchemaState::Indefinite => serde_json::Value::Null,
    }
}

/// Produces a JSON value based on the given schema.
///
/// This function generates a JSON value based on the provided schema state.
///
/// # Arguments
///
/// * `schema` - The schema state to produce JSON values for.
/// * `repeat_n` - The number of times to repeat generation (used for arrays at the JSON root).
///
/// # Returns
///
/// # Examples
///
/// ```
/// use drivel::{SchemaState, NumberType, produce};
///
/// // The inferred schema consists of an array with length = 1
/// let schema = SchemaState::Array {
///     min_length: 1,
///     max_length: 1,
///     schema: Box::new(SchemaState::Number(NumberType::Integer { min: 0, max: 100 })),
/// };
///
/// // Generate three values based on the schema
/// let json_data = produce(&schema, 3);
///
/// // Do something with the generated JSON data
/// println!("{}", json_data);
/// // Output: [23, 58, 12]
/// ```
pub fn produce(schema: &SchemaState, repeat_n: usize) -> serde_json::Value {
    produce_inner(schema, repeat_n, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};

    #[test]
    fn produces_full_json_integer_boundaries() {
        for (bound, expected) in [
            (i128::from(i64::MIN), serde_json::json!(i64::MIN)),
            ((1_i128 << 53) + 1, serde_json::json!((1_u64 << 53) + 1)),
            (i128::from(u64::MAX), serde_json::json!(u64::MAX)),
        ] {
            let schema = SchemaState::Number(NumberType::Integer {
                min: bound,
                max: bound,
            });
            assert_eq!(produce(&schema, 1), expected);
        }
    }

    #[test]
    fn generated_integer_values_stay_in_exact_range() {
        let mut rng = StdRng::seed_from_u64(0x1_17_E6_E2);
        let ranges = [
            (i128::from(i64::MIN), i128::from(i64::MAX)),
            ((1_i128 << 53) + 1, i128::from(u64::MAX)),
            (-1, i128::from(u64::MAX)),
        ];

        for (min, max) in ranges {
            for _ in 0..256 {
                let value = integer_in_range(&mut rng, min, max).unwrap();
                let number = json_number_from_i128(value).map(serde_json::Value::Number);
                let number = number.and_then(|value| {
                    value
                        .as_i64()
                        .map(i128::from)
                        .or_else(|| value.as_u64().map(i128::from))
                });
                assert!(number.is_some_and(|number| number >= min && number <= max));
            }
        }
    }

    #[test]
    fn generated_float_values_stay_finite_and_in_range() {
        let mut rng = StdRng::seed_from_u64(0xF10_A7);
        let adjacent = f64::from_bits(1.0_f64.to_bits() + 1);
        let ranges = [
            (5.0, 5.0),
            (1.0, adjacent),
            (f64::MAX / 2.0, f64::MAX),
            (-f64::MAX, f64::MAX),
            (42.0, f64::INFINITY),
            (f64::NEG_INFINITY, -42.0),
            (f64::NEG_INFINITY, f64::INFINITY),
        ];

        for (min, max) in ranges {
            for _ in 0..256 {
                let value = finite_float_in_range(&mut rng, min, max).unwrap();
                assert!(value.is_finite());
                assert!(value >= min && value <= max);
            }
        }
    }

    #[test]
    fn parsed_constraints_generate_values_within_bounds() {
        let mut rng = StdRng::seed_from_u64(0xB0_0D_5);
        let integer_schema = crate::parse_json_schema(&serde_json::json!({
            "type": "integer",
            "minimum": -1,
            "maximum": u64::MAX
        }))
        .unwrap();
        if let SchemaState::Number(NumberType::Integer { min, max }) = integer_schema {
            for _ in 0..256 {
                let value = integer_in_range(&mut rng, min, max).unwrap();
                assert!(value >= -1 && value <= i128::from(u64::MAX));
            }
        } else {
            panic!("integer constraints must parse as an integer range");
        }

        let float_schema = crate::parse_json_schema(&serde_json::json!({
            "type": "number",
            "minimum": -f64::MAX,
            "maximum": f64::MAX
        }))
        .unwrap();
        if let SchemaState::Number(NumberType::Float { min, max }) = float_schema {
            for _ in 0..256 {
                let value = finite_float_in_range(&mut rng, min, max).unwrap();
                assert!(value.is_finite());
                assert!(value >= -f64::MAX && value <= f64::MAX);
            }
        } else {
            panic!("number constraints must parse as a float range");
        }
    }
}
