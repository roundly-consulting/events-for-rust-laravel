//! Small text helpers PHP has built in (`strip_tags`, `FILTER_VALIDATE_EMAIL`, `mb_strimwidth`).

/// `value` without markup (PHP's `strip_tags`): a `<` that opens a tag, comment or
/// processing instruction runs to the next `>` outside a quoted attribute value; a `<` before
/// anything else stays.
#[must_use]
pub fn strip_tags(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(char) = chars.next() {
        if char == '<'
            && chars
                .peek()
                .is_some_and(|next| next.is_ascii_alphabetic() || matches!(next, '/' | '!' | '?'))
        {
            // A comment runs to `-->`, whatever it holds (PHP's comment state).
            let rest = chars.clone().take(3).collect::<String>();
            if rest == "!--" {
                let mut tail = String::new();
                for inner in chars.by_ref() {
                    tail.push(inner);
                    if tail.len() > 3 && tail.ends_with("-->") {
                        break;
                    }
                }
                continue;
            }
            // As PHP's state machine: a `>` inside a quoted attribute value doesn't end the tag.
            let mut quote = None;
            for inner in chars.by_ref() {
                match (quote, inner) {
                    (None, '>') => break,
                    (None, '"' | '\'') => quote = Some(inner),
                    (Some(open), _) if inner == open => quote = None,
                    _ => {}
                }
            }
            continue;
        }
        out.push(char);
    }
    out
}

/// Whether `value` is a plain mail address (`local@domain.tld`), as PHP's
/// `FILTER_VALIDATE_EMAIL` accepts for ordinary addresses.
#[must_use]
pub fn is_email(value: &str) -> bool {
    let Some((local, domain)) = value.rsplit_once('@') else {
        return false;
    };
    let local_ok = !local.is_empty()
        && local.len() <= 64
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local
            .chars()
            .all(|char| char.is_ascii_alphanumeric() || "!#$%&'*+/=?^_`{|}~.-".contains(char));
    let labels: Vec<&str> = domain.split('.').collect();
    let domain_ok = domain.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|char| char.is_ascii_alphanumeric() || char == '-')
        });
    local_ok && domain_ok
}

/// `value` cut to `width` characters, the last one an ellipsis when it was longer (PHP's
/// `mb_strimwidth($value, 0, $width, '…')` for text of single-width characters).
#[must_use]
pub fn trim_width(value: &str, width: usize) -> String {
    if value.chars().count() <= width {
        return value.to_owned();
    }
    let mut out: String = value.chars().take(width.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// `value` with runs of whitespace as one space, trimmed.
#[must_use]
pub fn squish(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_tags_like_php() {
        assert_eq!(strip_tags("<p>Hi <b>there</b></p> a < b"), "Hi there a < b");
        assert_eq!(strip_tags("x<!-- c -->y"), "xy");
    }

    #[test]
    fn a_quoted_bracket_does_not_end_the_tag() {
        assert_eq!(strip_tags(r#"<a title="x>y">Tickets</a> here"#), "Tickets here");
        assert_eq!(strip_tags("<a title='x>y'>Tickets</a> here"), "Tickets here");
        assert_eq!(strip_tags(r#"<a title="it's">ok</a>"#), "ok");
        assert_eq!(strip_tags("x<!-- it's > here -->y"), "xy");
    }

    #[test]
    fn validates_mail() {
        assert!(is_email("ana@example.com"));
        assert!(!is_email("ana@localhost"));
        assert!(!is_email("a..b@example.com"));
        assert!(!is_email("no-at.example.com"));
    }

    #[test]
    fn trims_to_width() {
        assert_eq!(trim_width("abcdef", 4), "abc…");
        assert_eq!(trim_width("abc", 4), "abc");
    }
}
