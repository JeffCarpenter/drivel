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

use crate::{
    schema::validate_string_enum_variants, EmptyStringEnumError, NumberType, SchemaState,
    StringType,
};

fn validate_string_enums(schema: &SchemaState) -> Result<(), EmptyStringEnumError> {
    match schema {
        SchemaState::String(StringType::Enum { variants }) => {
            validate_string_enum_variants(variants)
        }
        SchemaState::Nullable(inner) | SchemaState::Array { schema: inner, .. } => {
            validate_string_enums(inner)
        }
        SchemaState::Object { required, optional } => required
            .values()
            .chain(optional.values())
            .try_for_each(validate_string_enums),
        _ => Ok(()),
    }
}

fn sample_float(min: f64, max: f64) -> f64 {
    // Only supply missing endpoints. A one-sided bound beyond the usual
    // sampling window still admits its endpoint.
    let lo = if min == f64::NEG_INFINITY {
        max.min(-1e10)
    } else {
        min
    };
    let hi = if max == f64::INFINITY {
        min.max(1e10)
    } else {
        max
    };
    if lo == hi {
        return lo;
    }

    // rand's inclusive float sampler can overflow even for finite endpoints.
    // Interpolate across zero without forming hi - lo, then correct roundoff.
    let t = thread_rng().gen_range(0.0..=1.0);
    let sample = if lo < 0.0 && hi > 0.0 {
        lo * (1.0 - t) + hi * t
    } else {
        lo + (hi - lo) * t
    };
    sample.clamp(lo, hi)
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
                    let max = max_length.unwrap_or(min.max(32));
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
                    if variants.is_empty() {
                        // An empty enum has no valid member to produce.
                        String::new()
                    } else {
                        let variants_vec = variants.iter().cloned().collect::<Vec<_>>();
                        let idx = thread_rng().gen_range(0..variants_vec.len());
                        variants_vec[idx].clone()
                    }
                }
            };
            serde_json::Value::String(value)
        }
        SchemaState::Number(number_type) => match *number_type {
            NumberType::Integer { min, max } => {
                let number = if min != max {
                    thread_rng().gen_range(min..=max)
                } else {
                    min
                };
                serde_json::Value::Number(Number::from(number))
            }
            NumberType::Float { min, max } => {
                let number = sample_float(min, max);
                serde_json::Value::Number(Number::from_f64(number).expect("finite float sample"))
            }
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

/// Produces a `serde_json::Value` based on the given schema.
///
/// # Arguments
///
/// * `schema` - The schema state to produce JSON values for.
/// * `repeat_n` - The number of times to repeat generation (used for arrays at the JSON root).
///
/// # Empty enums
///
/// If generation reaches an empty string enum constructed through the Rust API, it emits an empty
/// JSON string (`""`) for that value. JSON Schema parsing rejects empty string enums.
/// Use [`try_produce`] to distinguish an empty enum from an enum whose only member is `""`.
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

/// Produces a JSON value after checking every string enum in the schema.
///
/// # Errors
///
/// Returns [`EmptyStringEnumError`] if a string enum has no variants, even in an optional
/// field, a nullable value, or an array that would generate no items. This check runs before
/// random generation and does not validate other schema constraints.
pub fn try_produce(
    schema: &SchemaState,
    repeat_n: usize,
) -> Result<serde_json::Value, EmptyStringEnumError> {
    validate_string_enums(schema)?;
    Ok(produce(schema, repeat_n))
}
