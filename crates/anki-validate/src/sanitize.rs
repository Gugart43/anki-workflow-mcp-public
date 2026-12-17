//! Deterministic field sanitization (`core/sanitize.py`).

use crate::vocab::{is_allowed_attribute, is_allowed_tag};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

fn comment_end(value: &str, start: usize) -> Option<usize> {
    let tail = &value[start..];
    if tail.starts_with("<!-->") {
        return Some(start + 5);
    }
    if tail.starts_with("<!--->") {
        return Some(start + 6);
    }
    ["-->", "--!>"]
        .iter()
        .filter_map(|marker| {
            value[start + 4..]
                .find(marker)
                .map(|pos| start + 4 + pos + marker.len())
        })
        .min()
}

pub(crate) fn comment_spans(value: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut pos = 0usize;
    while let Some(relative) = value[pos..].find("<!--") {
        let start = pos + relative;
        let Some(end) = comment_end(value, start) else {
            break;
        };
        spans.push((start, end));
        pos = end;
    }
    spans
}

pub(crate) fn mask_comments(value: &str, comments: &mut Vec<String>) -> String {
    let mut output = String::with_capacity(value.len());
    let mut pos = 0usize;
    let mut matched = false;
    for (start, end) in comment_spans(value) {
        matched = true;
        output.push_str(&value[pos..start]);
        let idx = comments.len();
        comments.push(value[start..end].to_owned());
        output.push_str(&format!("__COMMENT_TOKEN_{idx}__"));
        pos = end;
    }
    if !matched {
        return value.to_owned();
    }
    output.push_str(&value[pos..]);
    output
}

static ENTITY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"&(#\d+|#x[0-9a-fA-F]+|[a-zA-Z]+);").expect("valid entity regex"));

static BOLD_STAR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\*\*(.+?)\*\*").expect("valid bold star regex"));

static BOLD_UNDER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"__(.+?)__").expect("valid bold under regex"));

const AUTO_CLOSE_TAGS: &[&str] = &[
    "b", "strong", "i", "em", "u", "s", "small", "span", "code", "mark", "sub", "sup", "cite",
];

fn tag_spans(value: &str) -> Vec<(usize, usize, Option<&str>)> {
    let bytes = value.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let start = i;
        if i + 1 >= bytes.len()
            || !(matches!(bytes[i + 1], b'/' | b'!' | b'?') || bytes[i + 1].is_ascii_alphabetic())
        {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        let mut quote = None;
        while j < bytes.len() {
            let byte = bytes[j];
            match quote {
                Some(current) if byte == current => quote = None,
                Some(_) => {}
                None => match byte {
                    b'"' | b'\'' => quote = Some(byte),
                    b'>' => break,
                    _ => {}
                },
            }
            j += 1;
        }
        if j >= bytes.len() {
            spans.push((start, bytes.len(), None));
            break;
        }
        spans.push((start, j + 1, Some(&value[start..j + 1])));
        i = j + 1;
    }
    spans
}

fn parse_tag(full: &str) -> Option<(String, bool, bool, &str)> {
    let mut inner = full[1..full.len() - 1].trim();
    let closing = inner.starts_with('/');
    if closing {
        inner = inner[1..].trim_start();
    }
    let self_closing = !closing && inner.trim_end().ends_with('/');
    if self_closing {
        inner = inner.trim_end().strip_suffix('/')?.trim_end();
    }
    let name_end = inner
        .bytes()
        .position(|byte| !byte.is_ascii_alphanumeric())
        .unwrap_or(inner.len());
    if name_end == 0 || !inner.as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    Some((
        inner[..name_end].to_ascii_lowercase(),
        closing,
        self_closing,
        &inner[name_end..],
    ))
}

fn attribute_value_allowed(tag: &str, name: &str, value: Option<&str>) -> bool {
    let Some(raw) = value else {
        return false;
    };
    if tag == "img" && name == "src" {
        return crate::html_security::safe_img_src(raw);
    }
    if matches!(name, "width" | "height" | "colspan" | "rowspan") {
        return raw.bytes().all(|byte| byte.is_ascii_digit())
            && raw.bytes().any(|byte| byte != b'0');
    }
    true
}

fn parse_attributes(
    tag: &str,
    rest: &str,
    closing: bool,
) -> (Vec<(String, Option<String>)>, Vec<String>) {
    let bytes = rest.as_bytes();
    let mut allowed = Vec::new();
    let mut forbidden = Vec::new();
    let mut seen = HashSet::new();
    let mut malformed = false;
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'/' {
            forbidden.push("/".to_owned());
            malformed = true;
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'=' | b'/' | b'<' | b'>' | b'"' | b'\'' | b'`')
        {
            i += 1;
        }
        if start == i {
            forbidden.push("?".to_owned());
            malformed = true;
            i += 1;
            continue;
        }
        let name = rest[start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = None;
        let mut invalid_value = false;
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                forbidden.push(name.clone());
                malformed = true;
                seen.insert(name);
                break;
            }
            if matches!(bytes[i], b'"' | b'\'') {
                let quote = bytes[i];
                i += 1;
                let value_start = i;
                let mut end = None;
                while i < bytes.len() {
                    if bytes[i] == quote {
                        end = Some(i);
                        break;
                    }
                    i += 1;
                }
                if let Some(end) = end {
                    value = Some(rest[value_start..end].to_owned());
                    i = end + 1;
                    if i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
                        forbidden.push("?".to_owned());
                        malformed = true;
                    }
                } else {
                    value = Some(rest[value_start..].to_owned());
                    invalid_value = true;
                }
            } else {
                let value_start = i;
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && !matches!(bytes[i], b'<' | b'>')
                {
                    if matches!(bytes[i], b'=' | b'"' | b'\'' | b'`') {
                        invalid_value = true;
                    }
                    i += 1;
                }
                value = Some(rest[value_start..i].to_owned());
                if value_start == i {
                    invalid_value = true;
                }
            }
        }
        if invalid_value {
            forbidden.push(name.clone());
            malformed = true;
        } else {
            let is_allowed = !closing
                && !seen.contains(&name)
                && is_allowed_attribute(tag, &name)
                && attribute_value_allowed(tag, &name, value.as_deref());
            if is_allowed {
                allowed.push((name.clone(), value));
            } else {
                forbidden.push(name.clone());
            }
        }
        seen.insert(name);
    }
    if malformed {
        return (Vec::new(), forbidden);
    }
    (allowed, forbidden)
}

pub(crate) fn escape_attribute_value(value: &str) -> String {
    escape_bare_ampersands(value)
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn sanitize_attributes(value: &str) -> (String, Vec<String>) {
    let mut output = String::with_capacity(value.len());
    let mut fixes = Vec::new();
    let mut last = 0usize;
    for (start, end, full) in tag_spans(value) {
        output.push_str(&value[last..start]);
        let Some(full) = full else {
            output.push_str(&value[start..end].replace('<', "&lt;"));
            fixes.push("escaped_malformed_tag".to_owned());
            last = end;
            continue;
        };
        let Some((tag, closing, self_closing, rest)) = parse_tag(full) else {
            output.push_str(full);
            last = end;
            continue;
        };
        let (allowed, forbidden) = parse_attributes(&tag, rest, closing);
        if forbidden.is_empty() && rest.trim().is_empty() {
            output.push_str(full);
        } else if closing {
            output.push_str(&format!("</{tag}>"));
            fixes.extend(
                forbidden
                    .into_iter()
                    .map(|name| format!("removed_attribute_{name}")),
            );
        } else {
            output.push_str(&format!("<{tag}"));
            for (name, value) in allowed {
                output.push_str(&format!(
                    " {name}=\"{}\"",
                    escape_attribute_value(value.as_deref().unwrap_or(""))
                ));
            }
            if self_closing {
                output.push('/');
            }
            output.push('>');
            fixes.extend(
                forbidden
                    .into_iter()
                    .map(|name| format!("removed_attribute_{name}")),
            );
        }
        last = end;
    }
    output.push_str(&value[last..]);
    (output, fixes)
}

pub(crate) fn find_forbidden_attributes(value: &str) -> Vec<(String, String)> {
    let mut forbidden = Vec::new();
    let masked = mask_comments(value, &mut Vec::new());
    for (start, end, full) in tag_spans(&masked) {
        let Some(full) = full else {
            let raw = &masked[start..end];
            let bytes = raw.as_bytes();
            let name_start = if bytes.get(1) == Some(&b'/') { 2 } else { 1 };
            let mut name_end = name_start;
            while name_end < bytes.len() && bytes[name_end].is_ascii_alphanumeric() {
                name_end += 1;
            }
            let tag = if name_end > name_start && bytes[name_start].is_ascii_alphabetic() {
                raw[name_start..name_end].to_ascii_lowercase()
            } else {
                "?".to_owned()
            };
            forbidden.push((tag, "?".to_owned()));
            continue;
        };
        let Some((tag, closing, _self_closing, rest)) = parse_tag(full) else {
            continue;
        };
        let (_allowed, names) = parse_attributes(&tag, rest, closing);
        forbidden.extend(names.into_iter().map(|name| (tag.clone(), name)));
    }
    forbidden
}

fn convert_markdown_italic(input: &str, fixes: &mut Vec<String>) -> String {
    // Equivalent to: r"(?<!\*)\*([^\*\s][^\*]*?[^\*\s]|[^\*\s])\*(?!\*)"
    let bytes = input.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0;

    while i < n {
        if bytes[i] == b'*' {
            let prev_is_star = i > 0 && bytes[i - 1] == b'*';
            let next_is_star = i + 1 < n && bytes[i + 1] == b'*';
            if !prev_is_star && !next_is_star && i + 1 < n {
                // Find first closing single '*' (not '**') without crossing whitespace-only boundaries
                let mut j = i + 1;
                let mut found = None;
                while j < n {
                    if bytes[j] == b'*' {
                        let close_next_star = j + 1 < n && bytes[j + 1] == b'*';
                        if close_next_star {
                            // Hit '**' before closing '*' -> abort this candidate
                            break;
                        }
                        if j > i + 1 {
                            let inner = &input[i + 1..j];
                            let first_ws = inner.chars().next().is_some_and(char::is_whitespace);
                            let last_ws = inner.chars().last().is_some_and(char::is_whitespace);
                            if !first_ws && !last_ws {
                                found = Some(j);
                                break;
                            }
                        }
                        break;
                    }
                    j += 1;
                }
                if let Some(end_star) = found {
                    fixes.push("converted_markdown_italic".to_owned());
                    out.push_str("<i>");
                    out.push_str(&input[i + 1..end_star]);
                    out.push_str("</i>");
                    i = end_star + 1;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().expect("valid utf8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn escape_bare_ampersands(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in ENTITY_RE.find_iter(text) {
        if m.start() > last {
            out.push_str(&text[last..m.start()].replace('&', "&amp;"));
        }
        out.push_str(m.as_str());
        last = m.end();
    }
    if last < text.len() {
        out.push_str(&text[last..].replace('&', "&amp;"));
    }
    out
}

/// Sanitize a single card field value, matching `core/sanitize.py::sanitize_field`.
#[must_use]
pub fn sanitize_field(
    raw_value: &str,
    is_images_field: bool,
    convert_markdown: bool,
) -> (String, Vec<String>) {
    if raw_value.is_empty() {
        return (String::new(), Vec::new());
    }

    let mut value = raw_value.to_owned();
    let mut fixes: Vec<String> = Vec::new();

    // 1. Pipe escape
    if value.contains('|') {
        value = value.replace('|', "&#124;");
        fixes.push("escaped_pipe".to_owned());
    }

    // 2. Normalize raw physical newlines to <br>
    if value.contains('\r') || value.contains('\n') {
        value = value.replace("\r\n", "<br>").replace(['\r', '\n'], "<br>");
        fixes.push("normalized_newlines_to_br".to_owned());
    }

    // 3. Optional Markdown bold and italic conversion
    if convert_markdown {
        value = BOLD_STAR_RE
            .replace_all(&value, |caps: &regex::Captures<'_>| {
                fixes.push("converted_markdown_bold".to_owned());
                format!("<b>{}</b>", &caps[1])
            })
            .into_owned();
        value = BOLD_UNDER_RE
            .replace_all(&value, |caps: &regex::Captures<'_>| {
                fixes.push("converted_markdown_bold".to_owned());
                format!("<b>{}</b>", &caps[1])
            })
            .into_owned();
        value = convert_markdown_italic(&value, &mut fixes);
    }

    // 4. Mask comments temporarily
    let mut comments: Vec<String> = Vec::new();
    value = mask_comments(&value, &mut comments);

    let (cleaned_attributes, attribute_fixes) = sanitize_attributes(&value);
    value = cleaned_attributes;
    fixes.extend(attribute_fixes);

    // Tokenize allowed HTML tags vs plain text
    let mut tokens: Vec<(bool, String, String, bool, bool)> = Vec::new();
    let mut last_idx = 0;

    for (start, end, full) in tag_spans(&value) {
        let Some(full) = full else {
            continue;
        };
        if start > last_idx {
            tokens.push((
                false,
                value[last_idx..start].to_owned(),
                String::new(),
                false,
                false,
            ));
        }
        let Some((tag_name, is_close, self_closing, _rest)) = parse_tag(full) else {
            continue;
        };
        let is_allowed = is_allowed_tag(&tag_name, is_images_field);
        tokens.push((
            is_allowed,
            full.to_owned(),
            tag_name,
            is_close,
            self_closing,
        ));
        last_idx = end;
    }
    if last_idx < value.len() {
        tokens.push((
            false,
            value[last_idx..].to_owned(),
            String::new(),
            false,
            false,
        ));
    }

    // 5. Process non-tag tokens and track paired tags
    let mut out_tokens: Vec<String> = Vec::new();
    let mut tag_stack: Vec<String> = Vec::new();

    for (is_tag, mut text, tag_name, is_close, self_closing) in tokens {
        if is_tag {
            out_tokens.push(text.clone());
            let is_self_closing = self_closing || matches!(tag_name.as_str(), "br" | "hr" | "img");
            if !is_self_closing {
                if is_close {
                    if tag_stack.last().is_some_and(|top| top == &tag_name) {
                        tag_stack.pop();
                    } else if tag_stack.contains(&tag_name) {
                        while let Some(top) = tag_stack.last() {
                            if top == &tag_name {
                                tag_stack.pop();
                                break;
                            }
                            tag_stack.pop();
                        }
                    }
                } else if AUTO_CLOSE_TAGS.contains(&tag_name.as_str()) {
                    tag_stack.push(tag_name);
                }
            }
        } else {
            if text.contains("<=") {
                text = text.replace("<=", "&le;");
                fixes.push("escaped_inequality_le".to_owned());
            }
            if text.contains(">=") {
                text = text.replace(">=", "&ge;");
                fixes.push("escaped_inequality_ge".to_owned());
            }
            if text.contains('<') {
                text = text.replace('<', "&lt;");
                fixes.push("escaped_inequality_lt".to_owned());
            }
            if text.contains('>') {
                text = text.replace('>', "&gt;");
                fixes.push("escaped_inequality_gt".to_owned());
            }
            if text.contains('&') {
                let stripped = ENTITY_RE.replace_all(&text, "");
                if stripped.contains('&') {
                    text = escape_bare_ampersands(&text);
                    fixes.push("escaped_bare_amp".to_owned());
                }
            }
            out_tokens.push(text);
        }
    }

    // 6. Auto-close remaining open tags in reverse order
    while let Some(unclosed) = tag_stack.pop() {
        out_tokens.push(format!("</{unclosed}>"));
        fixes.push(format!("auto_closed_tag_{unclosed}"));
    }

    let mut result = out_tokens.concat();
    for (i, comm) in comments.into_iter().enumerate() {
        result = result.replace(&format!("__COMMENT_TOKEN_{i}__"), &comm);
    }

    let mut seen = HashSet::new();
    let deduped_fixes: Vec<String> = fixes
        .into_iter()
        .filter(|f| seen.insert(f.clone()))
        .collect();

    (result, deduped_fixes)
}
