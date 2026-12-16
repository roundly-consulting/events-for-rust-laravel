//! The API's request validation (the PHP twin's form requests): Laravel's rules and English
//! messages over the JSON body or the query string, the attribute names from
//! `events::validation.attributes`. A failure answers `422 {message, code: validation_failed,
//! errors}`, as the PHP `EventsRequest::failedValidation` does.

use package_toolkit_for_rust_laravel::translation;
use serde_json::{Map, Value};

use crate::NAMESPACE;

/// One rule of a field, in the order Laravel runs them.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Rule {
    /// Validate only when the key is present.
    Sometimes,
    /// `null` passes the rest.
    Nullable,
    /// Not missing, `null`, empty text or an empty list.
    Required,
    /// Required when the other field is filled.
    RequiredWith(&'static str),
    /// Required when the other field is missing.
    RequiredWithout(&'static str),
    /// When filled, the other field must be missing.
    Prohibits(&'static str),
    /// Must be missing or empty.
    Prohibited,
    /// One text or a map of locale → text, each at most this long (the PHP `text()`).
    Text(usize),
    /// A string.
    Str,
    /// At most this many characters (a string), this value (a number) or items (a list).
    Max(usize),
    /// At least this many items (a list) or this value (a number).
    Min(i64),
    /// Exactly this many characters.
    Size(usize),
    /// An integer (`FILTER_VALIDATE_INT`).
    Integer,
    /// A number.
    Numeric,
    /// A number greater than zero.
    Positive,
    /// A number no greater than this.
    MaxNumber(f64),
    /// `true`, `false`, `0`, `1`, `"0"`, `"1"`.
    Boolean,
    /// One of these values.
    In(&'static [&'static str]),
    /// An IANA zone, Laravel's `timezone:all`: a name of PHP's `listIdentifiers(ALL)`, no
    /// backward-compatible links (`Europe/Kiev`), whatever the host's time zone database holds.
    Timezone,
    /// `Y-m-d`.
    Date,
    /// A list or map.
    Array,
    /// A map with at most these keys.
    Keys(&'static [&'static str]),
    /// `^[a-z][a-z0-9_]{0,63}$`: an alias.
    Alias,
    /// An int or a string.
    Scalar,
    /// `^\d{1,12}(\.\d{1,4})?$`.
    Amount,
    /// A supported currency code.
    Currency,
    /// A latitude/longitude (the geolocation `CoordinatesRule`).
    Coordinates,
    /// `^[a-z][a-z0-9_]{0,63}:.+$`: an `alias:key` reference.
    Reference,
}

pub(crate) fn attribute(field: &str) -> String {
    let key = format!("{NAMESPACE}::validation.attributes.{field}");
    if translation::has(&key) {
        translation::trans(&key)
    } else {
        field.replace('_', " ")
    }
}

fn template(rule: &str) -> &'static str {
    match rule {
        "required" => "The :attribute field is required.",
        "required_with" => "The :attribute field is required when :values is present.",
        "required_without" => "The :attribute field is required when :values is not present.",
        "prohibits" => "The :attribute field prohibits :other from being present.",
        "prohibited" => "The :attribute field is prohibited.",
        "string" => "The :attribute field must be a string.",
        "array" => "The :attribute field must be an array.",
        "integer" => "The :attribute field must be an integer.",
        "numeric" => "The :attribute field must be a number.",
        "boolean" => "The :attribute field must be true or false.",
        "timezone" => "The :attribute field must be a valid timezone.",
        "date_format" => "The :attribute field must match the format :format.",
        "regex" => "The :attribute field format is invalid.",
        "distinct" => "The :attribute field has a duplicate value.",
        "max.string" => "The :attribute field must not be greater than :max characters.",
        "max.numeric" => "The :attribute field must not be greater than :max.",
        "max.array" => "The :attribute field must not have more than :max items.",
        "min.numeric" => "The :attribute field must be at least :min.",
        "min.array" => "The :attribute field must have at least :min items.",
        "size.string" => "The :attribute field must be :size characters.",
        "gt.numeric" => "The :attribute field must be greater than :value.",
        _ => "The selected :attribute is invalid.",
    }
}

/// The message of `rule` for `field`: the application's `validation.<rule>` line when it has
/// one, else Laravel's English one.
pub(crate) fn message(rule: &str, field: &str, replace: &[(&str, &str)]) -> String {
    let name = attribute(field);
    let mut all: Vec<(&str, &str)> = vec![("attribute", name.as_str())];
    all.extend_from_slice(replace);
    let key = format!("validation.{rule}");
    if translation::has(&key) {
        return translation::trans_with(&key, &all);
    }
    fill(template(rule), &all)
}

fn fill(template: &str, replace: &[(&str, &str)]) -> String {
    let mut text = template.to_owned();
    let mut ordered = replace.to_vec();
    // Longer names first, so `:attribute` never eats `:attributes`.
    ordered.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    for (name, value) in ordered {
        text = text.replace(&format!(":{name}"), value);
    }
    text
}

fn foreign(key: &str, field: &str) -> String {
    let name = attribute(field);
    translation::trans_with(key, &[("attribute", name.as_str())])
}

/// Trims every string and turns an empty one into `null` (Laravel's `TrimStrings` and
/// `ConvertEmptyStringsToNull` middleware).
pub(crate) fn normalize(value: Value) -> Value {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Value::Null
            } else {
                Value::String(trimmed.to_owned())
            }
        }
        Value::Array(items) => Value::Array(items.into_iter().map(normalize).collect()),
        Value::Object(map) => Value::Object(map.into_iter().map(|(key, value)| (key, normalize(value))).collect()),
        other => other,
    }
}

/// The largest float PHP prints without an exponent.
const PLAIN_FLOAT_LIMIT: f64 = 1e15;

/// A value as Laravel's `integer` rule (`FILTER_VALIDATE_INT`) reads it.
pub(crate) fn integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| {
            let float = number.as_f64()?;
            // Exact: the fraction is zero and the value is under 2^50, so the cast is lossless.
            #[allow(clippy::cast_possible_truncation)]
            (float.fract() == 0.0 && float.abs() < PLAIN_FLOAT_LIMIT).then_some(float as i64)
        }),
        Value::String(text) => {
            let trimmed = text.trim();
            let digits = trimmed.strip_prefix(['-', '+']).unwrap_or(trimmed);
            if digits.is_empty()
                || !digits.bytes().all(|byte| byte.is_ascii_digit())
                || (digits.len() > 1 && digits.starts_with('0'))
            {
                return None;
            }
            trimmed.parse().ok()
        }
        _ => None,
    }
}

/// A value as PHP's `is_numeric` reads it.
pub(crate) fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => {
            let trimmed = text.trim_start();
            if trimmed.is_empty() || trimmed.contains(['x', 'X', '_']) || trimmed.ends_with(char::is_whitespace) {
                return None;
            }
            trimmed.parse::<f64>().ok().filter(|parsed| parsed.is_finite())
        }
        _ => None,
    }
}

/// A value as Laravel's `boolean` rule reads it.
pub(crate) fn boolean(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(flag) => Some(*flag),
        Value::Number(number) => match number.as_i64() {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        },
        Value::String(text) => match text.as_str() {
            "0" | "false" => Some(false),
            "1" | "true" => Some(true),
            _ => None,
        },
        _ => None,
    }
}

/// The latitude and longitude of a `"lat,lng"` text or a `{latitude, longitude}` (or list) value
/// (the PHP `EventsRequest::coordinates` and `CoordinatesRule::extract`).
pub(crate) fn coordinates(value: &Value) -> Option<(f64, f64)> {
    let (latitude, longitude) = match value {
        Value::String(text) if text.contains(',') => {
            let (latitude, longitude) = text.split_once(',')?;
            (
                Value::String(latitude.trim().to_owned()),
                Value::String(longitude.trim().to_owned()),
            )
        }
        Value::Object(map) => (
            map.get("latitude")
                .or_else(|| map.get("lat"))
                .or_else(|| map.get("0"))?
                .clone(),
            map.get("longitude")
                .or_else(|| map.get("lng"))
                .or_else(|| map.get("lon"))
                .or_else(|| map.get("1"))?
                .clone(),
        ),
        Value::Array(items) => (items.first()?.clone(), items.get(1)?.clone()),
        _ => return None,
    };
    Some((number(&latitude)?, number(&longitude)?))
}

fn is_alias(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && text.len() <= 64
        && chars.all(|next| next.is_ascii_lowercase() || next.is_ascii_digit() || next == '_')
}

fn is_amount(text: &str) -> bool {
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (text, None),
    };
    let digits = |part: &str, max: usize| {
        !part.is_empty() && part.len() <= max && part.bytes().all(|byte| byte.is_ascii_digit())
    };
    digits(whole, 12) && fraction.is_none_or(|fraction| digits(fraction, 4))
}

fn is_locale(text: &str) -> bool {
    let bytes = text.as_bytes();
    let two = |slice: &[u8], lower: bool| {
        slice.len() == 2
            && slice.iter().all(|byte| {
                if lower {
                    byte.is_ascii_lowercase()
                } else {
                    byte.is_ascii_alphabetic()
                }
            })
    };
    match bytes.len() {
        2 => two(bytes, true),
        5 => two(&bytes[..2], true) && matches!(bytes[2], b'_' | b'-') && two(&bytes[3..], false),
        _ => false,
    }
}

fn filled(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::String(text)) => !text.trim().is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
        Some(_) => true,
    }
}

/// The value at a dotted path (`venue.name`, `tiers.0.name`).
pub(crate) fn at<'v>(values: &'v Map<String, Value>, path: &str) -> Option<&'v Value> {
    let mut parts = path.split('.');
    let mut current = values.get(parts.next()?)?;
    for part in parts {
        current = match current {
            Value::Object(map) => map.get(part)?,
            Value::Array(items) => items.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

/// The validated input of one request.
#[derive(Debug, Default)]
pub(crate) struct Input {
    values: Map<String, Value>,
    errors: Vec<(String, Vec<String>)>,
}

impl Input {
    /// The input after Laravel's trim and empty-to-null middleware.
    pub(crate) fn new(values: Map<String, Value>) -> Self {
        let values = match normalize(Value::Object(values)) {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        Self {
            values,
            errors: Vec::new(),
        }
    }

    /// Records a failure of `field`.
    pub(crate) fn fail(&mut self, field: &str, text: String) {
        match self.errors.iter_mut().find(|(name, _)| name == field) {
            Some((_, messages)) => messages.push(text),
            None => self.errors.push((field.to_owned(), vec![text])),
        }
    }

    fn failed(&self, field: &str) -> bool {
        self.errors.iter().any(|(name, _)| name == field)
    }

    /// Runs `rules` on `field` (a dotted path). The first failing rule wins, so each field
    /// carries one message.
    pub(crate) fn rules(&mut self, field: &str, rules: &[Rule]) {
        let present = at(&self.values, field).is_some();
        if rules.iter().any(|rule| matches!(rule, Rule::Sometimes)) && !present {
            return;
        }
        let value = at(&self.values, field).cloned();
        let nullable = rules.iter().any(|rule| matches!(rule, Rule::Nullable));
        // Laravel sizes a numeric value by its number when the field has a numeric rule, so a
        // query string's "1000" is a thousand, not four characters.
        let numeric = rules.iter().any(|rule| matches!(rule, Rule::Integer | Rule::Numeric));
        let sized = match &value {
            Some(text @ Value::String(_)) if numeric => {
                number(text).and_then(serde_json::Number::from_f64).map(Value::Number)
            }
            _ => None,
        };
        for rule in rules {
            let subject = match rule {
                Rule::Max(_) | Rule::Min(_) if sized.is_some() => sized.as_ref(),
                _ => value.as_ref(),
            };
            if let Some(text) = self.check(field, subject, *rule, nullable) {
                self.fail(field, text);
                return;
            }
        }
    }

    /// Reads a top-level object field as the list of its values, in order (PHP's
    /// `array_values`): a JSON object is an array to PHP, so `{"0": "jazz"}` is a list there.
    pub(crate) fn listed(&mut self, field: &str) {
        if let Some(value) = self.values.get_mut(field)
            && let Value::Object(map) = value
        {
            *value = Value::Array(std::mem::take(map).into_iter().map(|(_, item)| item).collect());
        }
    }

    /// Runs `rules` on `field` of every item of the list `list` (`tiers.*.name`). A list that
    /// already failed its own rules (too long, not a list) is not walked: its size is the
    /// client's, and one error says enough.
    pub(crate) fn each(&mut self, list: &str, field: Option<&str>, rules: &[Rule]) {
        if self.failed(list) {
            return;
        }
        let count = match at(&self.values, list) {
            Some(Value::Array(items)) => items.len(),
            _ => return,
        };
        for index in 0..count {
            let path = match field {
                Some(field) => format!("{list}.{index}.{field}"),
                None => format!("{list}.{index}"),
            };
            self.rules(&path, rules);
        }
    }

    #[allow(clippy::too_many_lines)]
    fn check(&self, field: &str, value: Option<&Value>, rule: Rule, nullable: bool) -> Option<String> {
        let is_null = value.is_none_or(Value::is_null);
        match rule {
            Rule::Sometimes | Rule::Nullable => None,
            Rule::Required => (!filled(value)).then(|| message("required", field, &[])),
            Rule::RequiredWith(other) => (filled(at(&self.values, other)) && !filled(value))
                .then(|| message("required_with", field, &[("values", &attribute(other))])),
            Rule::RequiredWithout(other) => (!filled(at(&self.values, other)) && !filled(value))
                .then(|| message("required_without", field, &[("values", &attribute(other))])),
            Rule::Prohibits(other) => (filled(value) && filled(at(&self.values, other)))
                .then(|| message("prohibits", field, &[("other", &attribute(other))])),
            Rule::Prohibited => filled(value).then(|| message("prohibited", field, &[])),
            // A missing optional field skips the rest; a `null` stops here when it's nullable.
            _ if value.is_none() => None,
            _ if is_null && nullable => None,
            Rule::Text(max) => {
                let ok = match value {
                    Some(Value::String(text)) => text.chars().count() <= max,
                    Some(Value::Null) => true,
                    Some(Value::Object(map)) => map.iter().all(|(locale, line)| {
                        is_locale(locale)
                            && match line {
                                Value::Null => true,
                                Value::String(text) => text.chars().count() <= max,
                                _ => false,
                            }
                    }),
                    _ => false,
                };
                (!ok).then(|| message("string", field, &[]))
            }
            Rule::Str => (!matches!(value, Some(Value::String(_)))).then(|| message("string", field, &[])),
            Rule::Max(max) => match value {
                Some(Value::String(text)) => {
                    (text.chars().count() > max).then(|| message("max.string", field, &[("max", &max.to_string())]))
                }
                Some(Value::Array(items)) => {
                    (items.len() > max).then(|| message("max.array", field, &[("max", &max.to_string())]))
                }
                Some(Value::Object(map)) => {
                    (map.len() > max).then(|| message("max.array", field, &[("max", &max.to_string())]))
                }
                Some(other) => number(other)
                    .filter(|number| *number > f64::from(u32::try_from(max).unwrap_or(u32::MAX)))
                    .map(|_| message("max.numeric", field, &[("max", &max.to_string())])),
                None => None,
            },
            Rule::Min(min) => match value {
                Some(Value::Array(items)) => (i64::try_from(items.len()).unwrap_or(i64::MAX) < min)
                    .then(|| message("min.array", field, &[("min", &min.to_string())])),
                Some(other) => integer(other)
                    .filter(|number| *number < min)
                    .map(|_| message("min.numeric", field, &[("min", &min.to_string())])),
                None => None,
            },
            Rule::Size(size) => match value {
                Some(Value::String(text)) => (text.chars().count() != size)
                    .then(|| message("size.string", field, &[("size", &size.to_string())])),
                _ => Some(message("size.string", field, &[("size", &size.to_string())])),
            },
            Rule::Integer => value
                .and_then(integer)
                .is_none()
                .then(|| message("integer", field, &[])),
            Rule::Numeric => value.and_then(number).is_none().then(|| message("numeric", field, &[])),
            Rule::Positive => value
                .and_then(number)
                .is_none_or(|number| number <= 0.0)
                .then(|| message("gt.numeric", field, &[("value", "0")])),
            Rule::MaxNumber(max) => value
                .and_then(number)
                .filter(|number| *number > max)
                .map(|_| message("max.numeric", field, &[("max", &format_number(max))])),
            Rule::Boolean => value
                .and_then(boolean)
                .is_none()
                .then(|| message("boolean", field, &[])),
            Rule::In(allowed) => (!matches!(value, Some(Value::String(text)) if allowed.contains(&text.as_str())))
                .then(|| message("in", field, &[])),
            Rule::Timezone => (!matches!(value, Some(Value::String(text)) if package_toolkit_for_rust_laravel::timezone::is_valid(text)))
                .then(|| message("timezone", field, &[])),
            Rule::Date => (!matches!(value, Some(Value::String(text)) if is_date(text)))
                .then(|| message("date_format", field, &[("format", "Y-m-d")])),
            Rule::Array => {
                (!matches!(value, Some(Value::Array(_) | Value::Object(_)))).then(|| message("array", field, &[]))
            }
            Rule::Keys(keys) => {
                (!matches!(value, Some(Value::Object(map)) if map.keys().all(|key| keys.contains(&key.as_str()))))
                    .then(|| message("array", field, &[]))
            }
            Rule::Alias => {
                (!matches!(value, Some(Value::String(text)) if is_alias(text))).then(|| message("regex", field, &[]))
            }
            Rule::Scalar => {
                (!matches!(value, Some(Value::String(_) | Value::Number(_)))).then(|| message("string", field, &[]))
            }
            Rule::Amount => {
                (!matches!(value, Some(Value::String(text)) if is_amount(text))).then(|| message("regex", field, &[]))
            }
            Rule::Currency => (!matches!(value, Some(Value::String(text))
                if money_for_rust_laravel::Currency::of(text).is_ok()))
            .then(|| foreign("money::validation.currency", field)),
            Rule::Coordinates => value
                .and_then(coordinates)
                .is_none_or(|(latitude, longitude)| {
                    !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude)
                })
                .then(|| foreign("geolocation::validation.coordinates", field)),
            Rule::Reference => (!matches!(value, Some(Value::String(text))
                if text.split_once(':').is_some_and(|(alias, key)| is_alias(alias) && !key.is_empty())))
            .then(|| message("regex", field, &[])),
        }
    }

    /// Flags duplicates in a list field (Laravel's `distinct` on `list.*`): every item another
    /// item equals, the first one too. A list that already failed its own rules (its `max`) is
    /// not scanned, and the scan is one counting pass, so a huge body costs linear time.
    pub(crate) fn distinct(&mut self, list: &str) {
        if self.failed(list) {
            return;
        }
        let Some(Value::Array(items)) = at(&self.values, list).cloned() else {
            return;
        };
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for item in &items {
            *counts.entry(item.to_string()).or_default() += 1;
        }
        for (index, item) in items.iter().enumerate() {
            let repeated = counts.get(&item.to_string()).is_some_and(|count| *count > 1);
            if repeated {
                let path = format!("{list}.{index}");
                if !self.failed(&path) {
                    self.fail(&path, message("distinct", &path, &[]));
                }
            }
        }
    }

    /// The errors, when there are any.
    pub(crate) fn finish(self) -> Result<Validated, Invalid> {
        if self.errors.is_empty() {
            Ok(Validated { values: self.values })
        } else {
            Err(Invalid { errors: self.errors })
        }
    }
}

fn format_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < PLAIN_FLOAT_LIMIT {
        format!("{value:.0}")
    } else {
        value.to_string()
    }
}

fn is_date(text: &str) -> bool {
    text.len() == 10 && text.parse::<laravel::time::civil::Date>().is_ok()
}

/// Input that failed its rules.
#[derive(Debug, Clone)]
pub(crate) struct Invalid {
    errors: Vec<(String, Vec<String>)>,
}

impl Invalid {
    /// One failure.
    pub(crate) fn one(field: &str, text: String) -> Self {
        Self {
            errors: vec![(field.to_owned(), vec![text])],
        }
    }

    /// The framework validator's errors, in its order.
    pub(crate) fn of_framework(invalid: &laravel::validation::InvalidInput) -> Self {
        let errors = match serde_json::to_value(invalid) {
            Ok(Value::Object(map)) => map
                .into_iter()
                .map(|(field, messages)| {
                    let messages = match messages {
                        Value::Array(items) => items.iter().filter_map(scalar_text).collect(),
                        other => scalar_text(&other).into_iter().collect(),
                    };
                    (field, messages)
                })
                .collect(),
            _ => Vec::new(),
        };
        Self { errors }
    }

    /// The `422` body.
    pub(crate) fn body(&self) -> Value {
        let first = self
            .errors
            .first()
            .and_then(|(_, messages)| messages.first())
            .cloned()
            .unwrap_or_default();
        let errors: Map<String, Value> = self
            .errors
            .iter()
            .map(|(field, messages)| (field.clone(), serde_json::json!(messages)))
            .collect();
        serde_json::json!({ "message": first, "code": "validation_failed", "errors": errors })
    }
}

/// Input that passed its rules.
#[derive(Debug, Clone, Default)]
pub(crate) struct Validated {
    values: Map<String, Value>,
}

impl Validated {
    pub(crate) fn get(&self, field: &str) -> Option<&Value> {
        at(&self.values, field)
    }

    /// Whether the field was sent (`null` included).
    pub(crate) fn has(&self, field: &str) -> bool {
        self.get(field).is_some()
    }

    pub(crate) fn text(&self, field: &str) -> Option<String> {
        self.get(field).and_then(Value::as_str).map(str::to_owned)
    }

    pub(crate) fn int(&self, field: &str) -> Option<i64> {
        self.get(field).and_then(integer)
    }

    pub(crate) fn flag(&self, field: &str) -> Option<bool> {
        self.get(field).and_then(boolean)
    }

    pub(crate) fn number(&self, field: &str) -> Option<f64> {
        self.get(field).and_then(number)
    }

    pub(crate) fn texts(&self, field: &str) -> Option<Vec<String>> {
        match self.get(field)? {
            Value::Array(items) => Some(items.iter().filter_map(scalar_text).collect()),
            _ => None,
        }
    }
}

/// A scalar as PHP's `(string)` cast gives it.
pub(crate) fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(if *flag { "1" } else { "" }.to_owned()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn integers_read_as_filter_validate_int_does() {
        assert_eq!(integer(&json!(" 12 ")), Some(12));
        assert_eq!(integer(&json!("012")), None);
        assert_eq!(integer(&json!(2.0)), Some(2));
        assert_eq!(integer(&json!(2.5)), None);
        assert_eq!(integer(&json!(true)), None);
    }

    #[test]
    fn numbers_read_as_is_numeric_does() {
        assert_eq!(number(&json!("1.5")), Some(1.5));
        assert_eq!(number(&json!(" 1.5")), Some(1.5));
        assert_eq!(number(&json!("1.5 ")), None);
        assert_eq!(number(&json!("0x1A")), None);
        assert_eq!(number(&json!("abc")), None);
    }

    #[test]
    fn coordinates_read_every_shape() {
        assert_eq!(coordinates(&json!("48.1, 17.1")), Some((48.1, 17.1)));
        assert_eq!(coordinates(&json!({"lat": 1, "lng": 2})), Some((1.0, 2.0)));
        assert_eq!(coordinates(&json!([1, "2"])), Some((1.0, 2.0)));
        assert_eq!(coordinates(&json!("48.1")), None);
    }

    #[test]
    fn amounts_locales_and_aliases_follow_the_php_patterns() {
        assert!(is_amount("10"));
        assert!(is_amount("10.1234"));
        assert!(!is_amount("10.12345"));
        assert!(!is_amount("-1"));
        assert!(!is_amount("1."));
        assert!(is_locale("en"));
        assert!(is_locale("pt_BR"));
        assert!(!is_locale("EN"));
        assert!(is_alias("user"));
        assert!(!is_alias("User"));
        assert!(is_date("2026-01-31"));
        assert!(!is_date("2026-02-31"));
    }

    #[test]
    fn strings_are_trimmed_and_blank_ones_become_null() {
        assert_eq!(
            normalize(json!({"a": "  x ", "b": " ", "c": ["", 1]})),
            json!({"a": "x", "b": null, "c": [null, 1]})
        );
    }

    #[test]
    fn numbers_print_without_a_fraction() {
        assert_eq!(format_number(500.0), "500");
        assert_eq!(format_number(0.5), "0.5");
    }
}
