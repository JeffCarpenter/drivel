use crate::schema::SchemaState;
use serde_json::Value;
use std::fmt;

/// Hard maximum nesting depth accepted by recursive drivel operations.
pub const MAX_NESTING_DEPTH: usize = 128;

/// Default nesting depth used by public operations.
pub const DEFAULT_MAX_NESTING_DEPTH: usize = MAX_NESTING_DEPTH;

/// Configurable nesting budget shared by parsing, inference, generation, and rendering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NestingBudget {
    max_depth: usize,
}

impl NestingBudget {
    /// Creates a budget, capped at the library's stack-safe hard maximum.
    pub const fn new(max_depth: usize) -> Self {
        Self {
            max_depth: if max_depth > MAX_NESTING_DEPTH {
                MAX_NESTING_DEPTH
            } else {
                max_depth
            },
        }
    }

    pub const fn max_depth(self) -> usize {
        self.max_depth
    }

    pub(crate) fn check(self, depth: usize) -> Result<(), NestingDepthError> {
        if depth > self.max_depth {
            Err(NestingDepthError {
                depth,
                max_depth: self.max_depth,
            })
        } else {
            Ok(())
        }
    }

    pub(crate) fn descend(self, depth: usize) -> Result<usize, NestingDepthError> {
        let child_depth = depth.checked_add(1).ok_or(NestingDepthError {
            depth,
            max_depth: self.max_depth,
        })?;
        self.check(child_depth)?;
        Ok(child_depth)
    }

    pub(crate) fn check_json(self, value: &Value) -> Result<(), NestingDepthError> {
        let mut pending = vec![(value, 0usize)];

        while let Some((value, depth)) = pending.pop() {
            self.check(depth)?;

            match value {
                Value::Array(values) => {
                    if !values.is_empty() {
                        let child_depth = self.descend(depth)?;
                        pending.extend(values.iter().map(|value| (value, child_depth)));
                    }
                }
                Value::Object(values) => {
                    if !values.is_empty() {
                        let child_depth = self.descend(depth)?;
                        pending.extend(values.values().map(|value| (value, child_depth)));
                    }
                }
                _ => {}
            }
        }

        Ok(())
    }

    pub(crate) fn check_schema(self, schema: &SchemaState) -> Result<(), NestingDepthError> {
        let mut pending = vec![(schema, 0usize)];

        while let Some((schema, depth)) = pending.pop() {
            self.check(depth)?;

            match schema {
                SchemaState::Nullable(inner) | SchemaState::Array { schema: inner, .. } => {
                    let child_depth = self.descend(depth)?;
                    pending.push((inner, child_depth));
                }
                SchemaState::Object { required, optional } => {
                    if !required.is_empty() || !optional.is_empty() {
                        let child_depth = self.descend(depth)?;
                        pending.extend(required.values().map(|value| (value, child_depth)));
                        pending.extend(optional.values().map(|value| (value, child_depth)));
                    }
                }
                _ => {}
            }
        }

        Ok(())
    }
}

impl Default for NestingBudget {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_NESTING_DEPTH)
    }
}

/// Error returned when an input exceeds its configured nesting budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NestingDepthError {
    depth: usize,
    max_depth: usize,
}

impl NestingDepthError {
    pub const fn depth(self) -> usize {
        self.depth
    }

    pub const fn max_depth(self) -> usize {
        self.max_depth
    }
}

impl fmt::Display for NestingDepthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "nesting depth {} exceeds configured maximum {}",
            self.depth, self.max_depth
        )
    }
}

impl std::error::Error for NestingDepthError {}

pub(crate) fn drop_json_values(values: Vec<Value>) {
    let mut pending = values;

    while let Some(value) = pending.pop() {
        match value {
            Value::Array(values) => pending.extend(values),
            Value::Object(values) => {
                pending.extend(values.into_iter().map(|(_, value)| value));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_budget_accepts_limit_and_rejects_next_level() {
        let budget = NestingBudget::new(2);
        let at_limit = serde_json::json!([[null]]);
        let over_limit = serde_json::json!([[[null]]]);

        assert!(budget.check_json(&at_limit).is_ok());
        assert_eq!(
            budget.check_json(&over_limit),
            Err(NestingDepthError {
                depth: 3,
                max_depth: 2,
            })
        );
    }

    #[test]
    fn budget_cannot_exceed_hard_maximum() {
        assert_eq!(
            NestingBudget::new(MAX_NESTING_DEPTH + 1).max_depth(),
            MAX_NESTING_DEPTH
        );
    }

    #[test]
    fn schema_budget_accepts_limit_and_rejects_next_level() {
        let budget = NestingBudget::new(1);
        let at_limit = SchemaState::Nullable(Box::new(SchemaState::Null));
        assert!(budget.check_schema(&at_limit).is_ok());
        let over_limit = SchemaState::Nullable(Box::new(at_limit));

        assert_eq!(
            budget.check_schema(&over_limit),
            Err(NestingDepthError {
                depth: 2,
                max_depth: 1,
            })
        );
    }
}
