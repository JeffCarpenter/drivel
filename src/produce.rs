use chrono::{DateTime, NaiveDate, SubsecRound, Utc};
use fake::{
    faker::{
        company::en::Buzzword,
        internet::en::{DomainSuffix, FreeEmail},
        lorem::en::Word,
    },
    Fake, Faker,
};
use rand::{random, seq::IteratorRandom, thread_rng, Rng};
use serde_json::Number;
use std::fmt;

use crate::{NumberType, SchemaState, StringType};

pub(crate) const DEFAULT_STRING_MAX_LENGTH: usize = 32;
pub(crate) const DEFAULT_ARRAY_MAX_LENGTH: usize = 16;
const DEFAULT_FLOAT_MIN: f64 = -1e10;
const DEFAULT_FLOAT_MAX: f64 = 1e10;

/// Resource limits applied while parsing and producing data from a schema.
#[derive(Clone, Copy, Debug)]
pub struct GenerationLimits {
    /// Maximum number of values in the input schema document.
    pub max_schema_nodes: usize,
    /// Maximum bytes occupied by keys and strings in the input schema document.
    pub max_schema_bytes: usize,
    /// Maximum nesting depth of generated values.
    pub max_depth: usize,
    /// Maximum number of JSON values materialized in one result.
    pub max_output_nodes: usize,
    /// Maximum conservative serialized size of one result.
    pub max_output_bytes: usize,
    /// Maximum generation operations performed for one result.
    pub max_work_units: usize,
    /// Maximum string length, in characters, accepted from schema constraints.
    pub max_string_length: usize,
    /// Maximum elements accepted for an array or root repetition.
    pub max_array_length: usize,
    /// Maximum distinct values accepted in a string enum.
    pub max_enum_variants: usize,
    /// Maximum combined UTF-8 bytes accepted in a string enum.
    pub max_enum_bytes: usize,
    /// Maximum width accepted for a sampled floating-point range.
    pub max_float_range: f64,
}

impl Default for GenerationLimits {
    fn default() -> Self {
        Self {
            max_schema_nodes: 10_000,
            max_schema_bytes: 8 * 1024 * 1024,
            max_depth: 64,
            max_output_nodes: 100_000,
            max_output_bytes: 16 * 1024 * 1024,
            max_work_units: 1_000_000,
            max_string_length: 262_144,
            max_array_length: 10_000,
            max_enum_variants: 10_000,
            max_enum_bytes: 4 * 1024 * 1024,
            max_float_range: 1e15,
        }
    }
}

impl GenerationLimits {
    pub(crate) fn validate(&self) -> Result<(), ProduceError> {
        if !self.max_float_range.is_finite() || self.max_float_range < 0.0 {
            return Err(ProduceError::InvalidLimits(
                "max_float_range must be a finite, non-negative number".to_string(),
            ));
        }
        Ok(())
    }
}

/// Errors returned when a schema cannot be generated safely.
#[derive(Debug, PartialEq, Eq)]
pub enum ProduceError {
    InvalidLimits(String),
    InvalidSchema(String),
    LimitExceeded(String),
}

impl fmt::Display for ProduceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProduceError::InvalidLimits(message) => {
                write!(f, "Invalid generation limits: {}", message)
            }
            ProduceError::InvalidSchema(message) => {
                write!(f, "Schema cannot be generated safely: {}", message)
            }
            ProduceError::LimitExceeded(message) => {
                write!(f, "Generation limit exceeded: {}", message)
            }
        }
    }
}

impl std::error::Error for ProduceError {}

pub(crate) fn effective_string_bounds(
    min_length: Option<usize>,
    max_length: Option<usize>,
) -> (usize, usize) {
    let min = min_length.unwrap_or(0);
    let max = max_length.unwrap_or(DEFAULT_STRING_MAX_LENGTH.max(min));
    (min, max)
}

pub(crate) fn effective_array_bounds(
    min_length: Option<usize>,
    max_length: Option<usize>,
) -> (usize, usize) {
    let min = min_length.unwrap_or(0);
    let max = max_length.unwrap_or(DEFAULT_ARRAY_MAX_LENGTH.max(min));
    (min, max)
}

pub(crate) fn effective_float_bounds(
    min: f64,
    max: f64,
    max_float_range: f64,
) -> Result<(f64, f64), ProduceError> {
    if min.is_nan() || max.is_nan() {
        return Err(ProduceError::InvalidSchema(
            "floating-point bounds cannot be NaN".to_string(),
        ));
    }

    let safe_min = if min == f64::NEG_INFINITY {
        if max.is_finite() {
            DEFAULT_FLOAT_MIN.min(max)
        } else {
            DEFAULT_FLOAT_MIN
        }
    } else if min.is_finite() {
        min
    } else {
        return Err(ProduceError::InvalidSchema(
            "floating-point minimum must be finite or negative infinity".to_string(),
        ));
    };

    let safe_max = if max == f64::INFINITY {
        if min.is_finite() {
            DEFAULT_FLOAT_MAX.max(min)
        } else {
            DEFAULT_FLOAT_MAX
        }
    } else if max.is_finite() {
        max
    } else {
        return Err(ProduceError::InvalidSchema(
            "floating-point maximum must be finite or positive infinity".to_string(),
        ));
    };

    if safe_min > safe_max {
        return Err(ProduceError::InvalidSchema(
            "floating-point minimum cannot be greater than maximum".to_string(),
        ));
    }

    let range = safe_max - safe_min;
    if !range.is_finite() || range > max_float_range {
        if min == f64::NEG_INFINITY && max.is_finite() {
            return Ok((max, max));
        }
        if max == f64::INFINITY && min.is_finite() {
            return Ok((min, min));
        }
        return Err(ProduceError::InvalidSchema(format!(
            "floating-point range exceeds the configured maximum width of {}",
            max_float_range
        )));
    }

    Ok((safe_min, safe_max))
}

#[derive(Default)]
struct SchemaValidation {
    nodes: usize,
    bytes: usize,
}

impl SchemaValidation {
    fn add_node(&mut self, limits: &GenerationLimits) -> Result<(), ProduceError> {
        self.nodes = add_with_limit(
            self.nodes,
            1,
            limits.max_schema_nodes,
            "schema node count",
        )?;
        Ok(())
    }

    fn add_bytes(
        &mut self,
        amount: usize,
        limits: &GenerationLimits,
    ) -> Result<(), ProduceError> {
        self.bytes = add_with_limit(
            self.bytes,
            amount,
            limits.max_schema_bytes,
            "schema string bytes",
        )?;
        Ok(())
    }
}

fn add_with_limit(
    current: usize,
    amount: usize,
    maximum: usize,
    label: &str,
) -> Result<usize, ProduceError> {
    let total = current.checked_add(amount).ok_or_else(|| {
        ProduceError::LimitExceeded(format!("{} overflowed while applying its limit", label))
    })?;
    if total > maximum {
        return Err(ProduceError::LimitExceeded(format!(
            "{} is {}, maximum is {}",
            label, total, maximum
        )));
    }
    Ok(total)
}

fn validate_schema(
    schema: &SchemaState,
    current_depth: usize,
    limits: &GenerationLimits,
    validation: &mut SchemaValidation,
) -> Result<(), ProduceError> {
    if current_depth > limits.max_depth {
        return Err(ProduceError::LimitExceeded(format!(
            "schema depth is {}, maximum is {}",
            current_depth, limits.max_depth
        )));
    }
    validation.add_node(limits)?;

    match schema {
        SchemaState::Initial
        | SchemaState::Null
        | SchemaState::Boolean
        | SchemaState::Indefinite => Ok(()),
        SchemaState::Nullable(inner) => {
            validate_schema(inner, current_depth + 1, limits, validation)
        }
        SchemaState::String(StringType::Unknown {
            min_length,
            max_length,
            ..
        }) => {
            let (min, max) = effective_string_bounds(*min_length, *max_length);
            if min > max {
                return Err(ProduceError::InvalidSchema(
                    "string minimum length cannot be greater than maximum length".to_string(),
                ));
            }
            if max > limits.max_string_length {
                return Err(ProduceError::LimitExceeded(format!(
                    "string length is {}, maximum is {}",
                    max, limits.max_string_length
                )));
            }
            Ok(())
        }
        SchemaState::String(StringType::Enum { variants }) => {
            if variants.is_empty() {
                return Err(ProduceError::InvalidSchema(
                    "string enum cannot be empty".to_string(),
                ));
            }
            if variants.len() > limits.max_enum_variants {
                return Err(ProduceError::LimitExceeded(format!(
                    "enum variant count is {}, maximum is {}",
                    variants.len(), limits.max_enum_variants
                )));
            }

            let mut enum_bytes = 0usize;
            for variant in variants {
                if variant.chars().count() > limits.max_string_length {
                    return Err(ProduceError::LimitExceeded(format!(
                        "enum string length exceeds the configured maximum of {}",
                        limits.max_string_length
                    )));
                }
                enum_bytes = add_with_limit(
                    enum_bytes,
                    variant.len(),
                    limits.max_enum_bytes,
                    "enum string bytes",
                )?;
            }
            validation.add_bytes(enum_bytes, limits)
        }
        SchemaState::String(_) => Ok(()),
        SchemaState::Number(NumberType::Integer { min, max }) => {
            if min > max {
                return Err(ProduceError::InvalidSchema(
                    "integer minimum cannot be greater than maximum".to_string(),
                ));
            }
            Ok(())
        }
        SchemaState::Number(NumberType::Float { min, max }) => {
            effective_float_bounds(*min, *max, limits.max_float_range)?;
            Ok(())
        }
        SchemaState::Array {
            min_length,
            max_length,
            schema,
        } => {
            if min_length > max_length {
                return Err(ProduceError::InvalidSchema(
                    "array minimum length cannot be greater than maximum length".to_string(),
                ));
            }
            if *max_length > limits.max_array_length {
                return Err(ProduceError::LimitExceeded(format!(
                    "array length is {}, maximum is {}",
                    max_length, limits.max_array_length
                )));
            }
            validate_schema(schema, current_depth + 1, limits, validation)
        }
        SchemaState::Object { required, optional } => {
            for (key, child) in required.iter().chain(optional.iter()) {
                validation.add_bytes(key.len(), limits)?;
                validate_schema(child, current_depth + 1, limits, validation)?;
            }
            Ok(())
        }
    }
}

struct GenerationBudget<'a> {
    limits: &'a GenerationLimits,
    nodes: usize,
    bytes: usize,
    work: usize,
}

impl<'a> GenerationBudget<'a> {
    fn new(limits: &'a GenerationLimits) -> Self {
        Self {
            limits,
            nodes: 0,
            bytes: 0,
            work: 0,
        }
    }

    fn consume_node(&mut self) -> Result<(), ProduceError> {
        self.nodes = add_with_limit(
            self.nodes,
            1,
            self.limits.max_output_nodes,
            "generated node count",
        )?;
        Ok(())
    }

    fn consume_bytes(&mut self, amount: usize) -> Result<(), ProduceError> {
        self.bytes = add_with_limit(
            self.bytes,
            amount,
            self.limits.max_output_bytes,
            "generated output bytes",
        )?;
        Ok(())
    }

    fn consume_work(&mut self, amount: usize) -> Result<(), ProduceError> {
        self.work = add_with_limit(
            self.work,
            amount,
            self.limits.max_work_units,
            "generation work units",
        )?;
        Ok(())
    }
}

fn encoded_string_bound(byte_length: usize) -> Result<usize, ProduceError> {
    byte_length
        .checked_mul(6)
        .and_then(|length| length.checked_add(2))
        .ok_or_else(|| {
            ProduceError::LimitExceeded(
                "encoded string size overflowed while applying its limit".to_string(),
            )
        })
}

fn produce_inner(
    schema: &SchemaState,
    repeat_n: usize,
    current_depth: usize,
    budget: &mut GenerationBudget<'_>,
) -> Result<serde_json::Value, ProduceError> {
    budget.consume_work(1)?;

    match schema {
        SchemaState::Initial | SchemaState::Null | SchemaState::Indefinite => {
            budget.consume_node()?;
            budget.consume_bytes(4)?;
            Ok(serde_json::Value::Null)
        }
        SchemaState::Nullable(inner) => {
            let should_return_null: bool = random();
            if should_return_null {
                budget.consume_node()?;
                budget.consume_bytes(4)?;
                Ok(serde_json::Value::Null)
            } else {
                produce_inner(inner, repeat_n, current_depth + 1, budget)
            }
        }
        SchemaState::String(string_type) => {
            budget.consume_node()?;
            let mut precharged_bytes = 0usize;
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
                    let (min, max) = effective_string_bounds(*min_length, *max_length);
                    let take_n = if min != max {
                        thread_rng().gen_range(min..=max)
                    } else {
                        min
                    };

                    budget.consume_work(take_n)?;
                    precharged_bytes = encoded_string_bound(take_n)?;
                    budget.consume_bytes(precharged_bytes)?;

                    if chars_seen.is_empty() {
                        take_n.fake()
                    } else {
                        (0..take_n)
                            .map(|_| {
                                let idx = thread_rng().gen_range(0..chars_seen.len());
                                chars_seen[idx]
                            })
                            .collect()
                    }
                }
                StringType::Enum { variants } => {
                    budget.consume_work(variants.len())?;
                    let mut rng = thread_rng();
                    let selected = variants.iter().choose(&mut rng).ok_or_else(|| {
                        ProduceError::InvalidSchema("string enum cannot be empty".to_string())
                    })?;
                    precharged_bytes = encoded_string_bound(selected.len())?;
                    budget.consume_bytes(precharged_bytes)?;
                    selected.clone()
                }
            };

            let actual_bytes = encoded_string_bound(value.len())?;
            if actual_bytes > precharged_bytes {
                budget.consume_bytes(actual_bytes - precharged_bytes)?;
            }
            Ok(serde_json::Value::String(value))
        }
        SchemaState::Number(number_type) => {
            budget.consume_node()?;
            budget.consume_bytes(32)?;
            match *number_type {
                NumberType::Integer { min, max } => {
                    let number = if min != max {
                        thread_rng().gen_range(min..=max)
                    } else {
                        min
                    };
                    Ok(serde_json::Value::Number(Number::from(number)))
                }
                NumberType::Float { min, max } => {
                    let (safe_min, safe_max) =
                        effective_float_bounds(min, max, budget.limits.max_float_range)?;
                    let number = if safe_min != safe_max {
                        thread_rng().gen_range(safe_min..=safe_max)
                    } else {
                        safe_min
                    };
                    let number = Number::from_f64(number).ok_or_else(|| {
                        ProduceError::InvalidSchema(
                            "generated floating-point number is not finite".to_string(),
                        )
                    })?;
                    Ok(serde_json::Value::Number(number))
                }
            }
        }
        SchemaState::Boolean => {
            budget.consume_node()?;
            budget.consume_bytes(5)?;
            Ok(serde_json::Value::Bool(random()))
        }
        SchemaState::Array {
            min_length,
            max_length,
            schema,
        } => {
            budget.consume_node()?;

            if schema.as_ref() == &SchemaState::Indefinite
                || schema.as_ref() == &SchemaState::Initial
            {
                budget.consume_bytes(2)?;
                return Ok(serde_json::Value::Array(vec![]));
            }

            let n_elements = if current_depth == 0 && repeat_n > 1 {
                repeat_n
            } else if min_length != max_length {
                thread_rng().gen_range(*min_length..=*max_length)
            } else {
                *min_length
            };

            if n_elements > budget.limits.max_array_length {
                return Err(ProduceError::LimitExceeded(format!(
                    "array repetition is {}, maximum is {}",
                    n_elements, budget.limits.max_array_length
                )));
            }
            budget.consume_bytes(2usize.saturating_add(n_elements.saturating_sub(1)))?;

            let mut data = Vec::new();
            for _ in 0..n_elements {
                data.push(produce_inner(
                    schema,
                    repeat_n,
                    current_depth + 1,
                    budget,
                )?);
            }
            Ok(serde_json::Value::Array(data))
        }
        SchemaState::Object { required, optional } => {
            budget.consume_node()?;
            budget.consume_bytes(2)?;
            let mut map = serde_json::Map::new();

            for (key, child) in required {
                budget.consume_bytes(encoded_string_bound(key.len())?.saturating_add(2))?;
                let value = produce_inner(child, repeat_n, current_depth + 1, budget)?;
                map.insert(key.clone(), value);
            }
            for (key, child) in optional {
                budget.consume_work(1)?;
                let should_include: bool = random();
                if should_include {
                    budget.consume_bytes(encoded_string_bound(key.len())?.saturating_add(2))?;
                    let value = produce_inner(child, repeat_n, current_depth + 1, budget)?;
                    map.insert(key.clone(), value);
                }
            }
            Ok(serde_json::Value::Object(map))
        }
    }
}

/// Produces a JSON value using explicit resource limits.
pub fn produce_with_limits(
    schema: &SchemaState,
    repeat_n: usize,
    limits: &GenerationLimits,
) -> Result<serde_json::Value, ProduceError> {
    limits.validate()?;

    if repeat_n > limits.max_array_length {
        return Err(ProduceError::LimitExceeded(format!(
            "root repetition is {}, maximum is {}",
            repeat_n, limits.max_array_length
        )));
    }

    let mut validation = SchemaValidation::default();
    validate_schema(schema, 0, limits, &mut validation)?;

    let mut budget = GenerationBudget::new(limits);
    produce_inner(schema, repeat_n, 0, &mut budget)
}

/// Produces a JSON value based on the given schema using default resource limits.
///
/// # Examples
///
/// ```
/// use drivel::{produce, NumberType, SchemaState};
///
/// let schema = SchemaState::Array {
///     min_length: 1,
///     max_length: 1,
///     schema: Box::new(SchemaState::Number(NumberType::Integer { min: 0, max: 100 })),
/// };
///
/// let json_data = produce(&schema, 3).expect("the schema is within default limits");
/// assert_eq!(json_data.as_array().unwrap().len(), 3);
/// ```
pub fn produce(
    schema: &SchemaState,
    repeat_n: usize,
) -> Result<serde_json::Value, ProduceError> {
    produce_with_limits(schema, repeat_n, &GenerationLimits::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_json_schema;
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn preserves_root_repetition() {
        let schema = SchemaState::Array {
            min_length: 1,
            max_length: 1,
            schema: Box::new(SchemaState::Boolean),
        };

        let value = produce(&schema, 3).expect("ordinary repetition should be accepted");
        assert_eq!(value.as_array().unwrap().len(), 3);
    }

    #[test]
    fn handles_one_sided_string_minimum() {
        let schema = parse_json_schema(&json!({"type": "string", "minLength": 33}))
            .expect("bounded schema should parse");

        let value = produce(&schema, 1).expect("effective string bounds should be ordered");
        assert_eq!(value.as_str().unwrap().chars().count(), 33);
    }

    #[test]
    fn handles_one_sided_array_minimum() {
        let schema = parse_json_schema(&json!({
            "type": "array",
            "items": {"type": "boolean"},
            "minItems": 17
        }))
        .expect("bounded schema should parse");

        let value = produce(&schema, 1).expect("effective array bounds should be ordered");
        assert_eq!(value.as_array().unwrap().len(), 17);
    }

    #[test]
    fn handles_one_sided_large_float_minimum() {
        let schema = parse_json_schema(&json!({
            "type": "number",
            "minimum": 10_000_000_001.0
        }))
        .expect("one-sided float schema should parse");

        let value = produce(&schema, 1).expect("one-sided float bounds should be normalized");
        assert_eq!(value.as_f64().unwrap(), 10_000_000_001.0);
    }

    #[test]
    fn rejects_oversized_repetition() {
        let schema = SchemaState::Array {
            min_length: 1,
            max_length: 1,
            schema: Box::new(SchemaState::Boolean),
        };
        let limits = GenerationLimits {
            max_array_length: 2,
            ..GenerationLimits::default()
        };

        assert!(matches!(
            produce_with_limits(&schema, 3, &limits),
            Err(ProduceError::LimitExceeded(_))
        ));
    }

    #[test]
    fn stops_nested_generation_at_budget() {
        let schema = SchemaState::Array {
            min_length: 2,
            max_length: 2,
            schema: Box::new(SchemaState::Array {
                min_length: 2,
                max_length: 2,
                schema: Box::new(SchemaState::Boolean),
            }),
        };
        let limits = GenerationLimits {
            max_output_nodes: 3,
            ..GenerationLimits::default()
        };

        assert!(matches!(
            produce_with_limits(&schema, 1, &limits),
            Err(ProduceError::LimitExceeded(_))
        ));
    }

    #[test]
    fn enum_generation_returns_a_member() {
        let variants = HashSet::from(["alpha".to_string(), "beta".to_string()]);
        let schema = SchemaState::String(StringType::Enum {
            variants: variants.clone(),
        });

        let value = produce(&schema, 1).expect("small enum should be accepted");
        assert!(variants.contains(value.as_str().unwrap()));
    }
}
