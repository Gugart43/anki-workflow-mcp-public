"""core/sanitize.py — Deterministic sanitization & auto-repair engine for Anki card fields.

Solves the critical fragility of long free-text fields in clinical flashcards:
  - Preserves legitimate HTML tags (<b>, <i>, <code>, <span>, <br>, <ul>, <li>, <figure>, <img>...)
  - Automatically escapes mathematical & clinical comparisons (< 10, > 50, <= 5, >= 3, p < 0.05)
    into &lt;, &gt;, &le;, &ge;
  - Automatically escapes bare '&' into '&amp;' without double-escaping existing entities
  - Normalizes raw physical newlines (\\r\\n, \\r, \\n) into <br>
  - Escapes raw delimiter pipes '|' into '&#124;'
  - Converts basic markdown formatting (**bold** -> <b>, *italic* -> <i>) to valid HTML
  - Automatically closes simple unclosed paired inline tags to avoid FMT.TAG_UNCLOSED
"""

from __future__ import annotations

import re
from collections.abc import Iterator
from typing import Literal

from anki_mcp.core.vocab import ALLOWED_TAGS, IMAGES_ONLY_TAGS, allowed_attrs_for

# Allowed tags set
_ALL_ALLOWED = ALLOWED_TAGS
_ALL_IMAGES = ALLOWED_TAGS | IMAGES_ONLY_TAGS

#: Hard input cap (characters) for :func:`sanitize_field`.
#:
#: A single Anki field is prose, not a document: 100k characters is roughly 50 pages.
#: Refusing up front turns a pathological input into a clear diagnostic instead of a
#: long scan, and bounds the cost of every downstream check.
MAX_FIELD_CHARS: int = 100_000


class SanitizeInputTooLarge(ValueError):
    """Raised when a field exceeds :data:`MAX_FIELD_CHARS` (code ``SANITIZE.INPUT_TOO_LARGE``)."""


# Valid entity matcher: &name; or &#123; or &#x1a;
_ENTITY_RE = re.compile(r"""&(#\d+|#x[0-9a-fA-F]+|[a-zA-Z]+);""")

# Paired tags that should be tracked for auto-closing if unclosed
_AUTO_CLOSE_TAGS = (
    "b",
    "strong",
    "i",
    "em",
    "u",
    "s",
    "small",
    "span",
    "code",
    "mark",
    "sub",
    "sup",
    "cite",
)

_COMMENT_TOKEN = "__COMMENT_TOKEN_{}__"


def is_safe_img_src(value: str) -> bool:
    return (
        bool(value)
        and ".." not in value
        and all(ch.isascii() and (ch.isalnum() or ch in "_-.") for ch in value)
    )


def _attribute_value_allowed(tag: str, name: str, value: str | None) -> bool:
    if value is None:
        return False
    if tag == "img" and name == "src":
        return is_safe_img_src(value)
    if name in {"width", "height", "colspan", "rowspan"}:
        return (
            value.isascii()
            and value.isdigit()
            and any(ch != "0" for ch in value)
        )
    return True


def escape_attribute_value(value: str) -> str:
    escaped = re.sub(r"&(?!(#\d+|#x[0-9a-fA-F]+|[a-zA-Z]+);)", "&amp;", value)
    return (
        escaped.replace('"', "&quot;")
        .replace("'", "&#x27;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")
    )


def _tag_spans(value: str) -> list[tuple[int, int, str | None]]:
    spans: list[tuple[int, int, str | None]] = []
    i = 0
    while i < len(value):
        if value[i] != "<":
            i += 1
            continue
        start = i
        if i + 1 >= len(value) or not (
            value[i + 1] in "/!?" or (value[i + 1].isascii() and value[i + 1].isalpha())
        ):
            i += 1
            continue
        j = i + 1
        quote: str | None = None
        while j < len(value):
            ch = value[j]
            if quote is not None:
                if ch == quote:
                    quote = None
            elif ch in {'"', "'"}:
                quote = ch
            elif ch == ">":
                break
            j += 1
        if j >= len(value):
            spans.append((start, len(value), None))
            break
        spans.append((start, j + 1, value[start : j + 1]))
        i = j + 1
    return spans


def _parse_tag(full: str) -> tuple[str, bool, bool, str] | None:
    inner = full[1:-1].strip()
    closing = inner.startswith("/")
    if closing:
        inner = inner[1:].lstrip()
    self_closing = not closing and inner.rstrip().endswith("/")
    if self_closing:
        inner = inner.rstrip()[:-1].rstrip()
    match = re.match(r"[a-zA-Z][a-zA-Z0-9]*", inner)
    if match is None:
        return None
    return match.group(0).lower(), closing, self_closing, inner[match.end() :]


def _is_ascii_whitespace(ch: str) -> bool:
    return ch in " \t\n\r\f"


def _parse_attributes(
    tag: str, rest: str, closing: bool
) -> tuple[list[tuple[str, str | None]], list[str]]:
    allowed: list[tuple[str, str | None]] = []
    forbidden: list[str] = []
    seen: set[str] = set()
    malformed = False
    i = 0
    while i < len(rest):
        while i < len(rest) and _is_ascii_whitespace(rest[i]):
            i += 1
        if i >= len(rest):
            break
        if rest[i] == "/":
            forbidden.append("/")
            malformed = True
            i += 1
            continue
        start = i
        while (
            i < len(rest)
            and not _is_ascii_whitespace(rest[i])
            and rest[i] not in "=/<>\"'`"
        ):
            i += 1
        if start == i:
            forbidden.append("?")
            malformed = True
            i += 1
            continue
        name = rest[start:i].lower()
        while i < len(rest) and _is_ascii_whitespace(rest[i]):
            i += 1
        value: str | None = None
        invalid_value = False
        if i < len(rest) and rest[i] == "=":
            i += 1
            while i < len(rest) and _is_ascii_whitespace(rest[i]):
                i += 1
            if i >= len(rest):
                forbidden.append(name)
                malformed = True
                seen.add(name)
                break
            if rest[i] in {'"', "'"}:
                quote = rest[i]
                i += 1
                start = i
                end = rest.find(quote, i)
                if end < 0:
                    value = rest[start:]
                    i = len(rest)
                    invalid_value = True
                else:
                    value = rest[start:end]
                    i = end + 1
                    if (
                        i < len(rest)
                        and not _is_ascii_whitespace(rest[i])
                        and rest[i] != "/"
                    ):
                        forbidden.append("?")
                        malformed = True
            else:
                start = i
                while (
                    i < len(rest)
                    and not _is_ascii_whitespace(rest[i])
                    and rest[i] not in "<>"
                ):
                    if rest[i] in "=\"'`":
                        invalid_value = True
                    i += 1
                value = rest[start:i]
                if start == i:
                    invalid_value = True
        if invalid_value:
            forbidden.append(name)
            malformed = True
        else:
            is_allowed = (
                not closing
                and name not in seen
                and name in allowed_attrs_for(tag)
                and _attribute_value_allowed(tag, name, value)
            )
            if is_allowed:
                allowed.append((name, value))
            else:
                forbidden.append(name)
        seen.add(name)
    if malformed:
        return [], forbidden
    return allowed, forbidden


def _sanitize_attributes(value: str) -> tuple[str, list[str]]:
    output: list[str] = []
    fixes: list[str] = []
    last = 0
    for start, end, full in _tag_spans(value):
        output.append(value[last:start])
        if full is None:
            output.append(value[start:end].replace("<", "&lt;"))
            fixes.append("escaped_malformed_tag")
            last = end
            continue
        parsed = _parse_tag(full)
        if parsed is None:
            output.append(full)
            last = end
            continue
        tag, closing, self_closing, rest = parsed
        allowed, forbidden = _parse_attributes(tag, rest, closing)
        if not forbidden and not rest.strip():
            output.append(full)
        elif closing:
            output.append(f"</{tag}>")
            fixes.extend(f"removed_attribute_{name}" for name in forbidden)
        else:
            replacement = [f"<{tag}"]
            for name, attr_value in allowed:
                replacement.append(f' {name}="{escape_attribute_value(attr_value or "")}"')
            if self_closing:
                replacement.append("/")
            replacement.append(">")
            output.append("".join(replacement))
            fixes.extend(f"removed_attribute_{name}" for name in forbidden)
        last = end
    output.append(value[last:])
    return "".join(output), fixes


def find_forbidden_attributes(value: str) -> list[tuple[str, str]]:
    forbidden: list[tuple[str, str]] = []
    masked = _mask_comments(value, [])
    for start, end, full in _tag_spans(masked):
        if full is None:
            match = re.match(r"</?([a-zA-Z][a-zA-Z0-9]*)", masked[start:end])
            tag = match.group(1).lower() if match else "?"
            forbidden.append((tag, "?"))
            continue
        parsed = _parse_tag(full)
        if parsed is None:
            continue
        tag, closing, _self_closing, rest = parsed
        _allowed, names = _parse_attributes(tag, rest, closing)
        forbidden.extend((tag, name) for name in names)
    return forbidden


def _is_ascii_letter(ch: str) -> bool:
    return "a" <= ch <= "z" or "A" <= ch <= "Z"


def _is_ascii_alnum(ch: str) -> bool:
    return _is_ascii_letter(ch) or "0" <= ch <= "9"


def _comment_end(value: str, start: int) -> int | None:
    if value.startswith("<!-->", start):
        return start + 5
    if value.startswith("<!--->", start):
        return start + 6
    ends = []
    for marker in ("-->", "--!>"):
        pos = value.find(marker, start + 4)
        if pos >= 0:
            ends.append(pos + len(marker))
    return min(ends) if ends else None


def _comment_spans(value: str) -> Iterator[tuple[int, int]]:
    pos = 0
    while True:
        start = value.find("<!--", pos)
        if start < 0:
            return
        end = _comment_end(value, start)
        if end is None:
            return
        yield start, end
        pos = end


def _mask_comments(value: str, comments: list[str]) -> str:
    """Replace every HTML5 comment with a placeholder token, in one linear pass."""
    out: list[str] = []
    pos = 0
    for start, end in _comment_spans(value):
        out.append(value[pos:start])
        out.append(_COMMENT_TOKEN.format(len(comments)))
        comments.append(value[start:end])
        pos = end
    if not out:
        return value
    out.append(value[pos:])
    return "".join(out)


def _iter_tags(value: str) -> Iterator[tuple[int, int, bool, str, bool]]:
    for start, end, full in _tag_spans(value):
        if full is None:
            continue
        parsed = _parse_tag(full)
        if parsed is None:
            continue
        name, closing, self_closing, _rest = parsed
        yield start, end, closing, name, self_closing


def sanitize_field(
    value: str,
    *,
    is_images_field: bool = False,
    convert_markdown: bool = True,
) -> tuple[str, list[str]]:
    """Normalize a card field and remove active or unknown HTML attributes.

    Returns (sanitized_string, list_of_fixes_applied).

    Raises:
        SanitizeInputTooLarge: when *value* exceeds :data:`MAX_FIELD_CHARS`.
    """
    if not value:
        return "", []

    if len(value) > MAX_FIELD_CHARS:
        raise SanitizeInputTooLarge(
            f"SANITIZE.INPUT_TOO_LARGE: field has {len(value)} characters "
            f"(limit {MAX_FIELD_CHARS}); split the content into smaller fields "
            "before sanitizing"
        )

    fixes: list[str] = []

    # 1. Pipe escape — must be done so CSV parsing never splits fields
    if "|" in value:
        value = value.replace("|", "&#124;")
        fixes.append("escaped_pipe")

    # 2. Normalize raw physical newlines to <br>
    if "\r" in value or "\n" in value:
        value = value.replace("\r\n", "<br>").replace("\r", "<br>").replace("\n", "<br>")
        fixes.append("normalized_newlines_to_br")

    # 3. Optional Markdown bold and italic conversion
    if convert_markdown:
        # Convert **bold** or __bold__ to <b>...</b>
        def _bold_repl(m: re.Match[str]) -> str:
            fixes.append("converted_markdown_bold")
            return f"<b>{m.group(1)}</b>"

        value = re.sub(r"\*\*(.+?)\*\*", _bold_repl, value)
        value = re.sub(r"__(.+?)__", _bold_repl, value)

        # Convert *italic* or _italic_ (avoiding intra-word or already processed)
        def _italic_repl(m: re.Match[str]) -> str:
            fixes.append("converted_markdown_italic")
            return f"<i>{m.group(1)}</i>"

        value = re.sub(r"(?<!\*)\*([^\*\s][^\*]*?[^\*\s]|[^\*\s])\*(?!\*)", _italic_repl, value)

    # 4. Tokenize allowed HTML comments and tags vs plain text
    allowed = _ALL_IMAGES if is_images_field else _ALL_ALLOWED

    # Mask comments temporarily (linear scan, never backtracks)
    comments: list[str] = []
    value = _mask_comments(value, comments)
    value, attribute_fixes = _sanitize_attributes(value)
    fixes.extend(attribute_fixes)

    tokens: list[
        tuple[bool, str, str, bool, bool]
    ] = []  # (is_tag, text, name, close, self_closing)
    last_idx = 0

    for start, end, is_close, tag_name, is_self_closing in _iter_tags(value):
        if start > last_idx:
            tokens.append((False, value[last_idx:start], "", False, False))

        raw_tag = value[start:end]
        name = tag_name.lower()
        tokens.append((name in allowed, raw_tag, name, is_close, is_self_closing))
        last_idx = end

    if last_idx < len(value):
        tokens.append((False, value[last_idx:], "", False, False))

    # 5. Process non-tag tokens: escape inequalities and bare &
    out_tokens: list[str] = []
    tag_stack: list[str] = []

    for is_tag, text, tname, is_close, is_self_closing in tokens:
        if is_tag:
            out_tokens.append(text)
            # Track paired tags (metadata comes from the scanner, no re-parse)
            if not (is_self_closing or tname in {"br", "hr", "img"}):
                if is_close:
                    if tag_stack and tag_stack[-1] == tname:
                        tag_stack.pop()
                    elif tname in tag_stack:
                        # pop until matching
                        while tag_stack and tag_stack[-1] != tname:
                            tag_stack.pop()
                        if tag_stack:
                            tag_stack.pop()
                elif tname in _AUTO_CLOSE_TAGS:
                    tag_stack.append(tname)
        else:
            # Non-tag text: escape inequalities
            if "<=" in text:
                text = text.replace("<=", "&le;")
                fixes.append("escaped_inequality_le")
            if ">=" in text:
                text = text.replace(">=", "&ge;")
                fixes.append("escaped_inequality_ge")
            if "<" in text:
                text = text.replace("<", "&lt;")
                fixes.append("escaped_inequality_lt")
            if ">" in text:
                text = text.replace(">", "&gt;")
                fixes.append("escaped_inequality_gt")

            # Escape bare & (not start of valid entity)
            if "&" in text:
                escaped_amp = _ENTITY_RE.sub("", text)
                if "&" in escaped_amp:
                    text = re.sub(r"&(?!(#\d+|#x[0-9a-fA-F]+|[a-zA-Z]+);)", "&amp;", text)
                    fixes.append("escaped_bare_amp")

            out_tokens.append(text)

    # 6. Auto-close remaining open tags in reverse order
    while tag_stack:
        unclosed = tag_stack.pop()
        out_tokens.append(f"</{unclosed}>")
        fixes.append(f"auto_closed_tag_{unclosed}")

    result = "".join(out_tokens)

    # Restore comments
    for i, comm in enumerate(comments):
        result = result.replace(f"__COMMENT_TOKEN_{i}__", comm)

    # Remove duplicates from fixes while preserving order
    deduped_fixes = list(dict.fromkeys(fixes))
    return result, deduped_fixes


def auto_fix_csv_line(
    line: str,
    note_type: Literal["QA", "CLOZE"],
    *,
    expected_columns: int = 7,
) -> tuple[str, list[str]]:
    """Sanitize and repair a single pipe-delimited CSV line."""
    line = line.strip("\r\n")
    if not line:
        return "", []

    cols = line.split("|")
    fixes: list[str] = []

    # If row had extra columns due to unescaped pipes, try to reconcile
    if len(cols) > expected_columns:
        # Heuristic: columns 3 (Notas Adicionais) or 0 (Enunciado/Sentenca) usually contain unescaped pipes
        excess = len(cols) - expected_columns
        # Merge columns at index 3 (Notas Adicionais)
        notas_merged = "&#124;".join(cols[3 : 3 + excess + 1])
        cols = [*cols[:3], notas_merged, *cols[3 + excess + 1 :]]
        fixes.append(f"reconciled_excess_columns_{excess}")

    # Pad if missing columns
    while len(cols) < expected_columns:
        cols.append("")
        fixes.append("padded_missing_column")

    # Sanitize each column
    sanitized_cols = []
    for idx, col in enumerate(cols):
        is_images = idx == 4 if note_type == "QA" else idx == 3
        clean_val, col_fixes = sanitize_field(col, is_images_field=is_images)
        sanitized_cols.append(clean_val)
        if col_fixes:
            fixes.extend([f"col_{idx}:{f}" for f in col_fixes])

    return "|".join(sanitized_cols), fixes


def auto_fix_csv_block(
    csv_text: str,
    note_type: Literal["QA", "CLOZE"],
) -> tuple[str, list[str]]:
    """Auto-repair an entire CSV block (header + data rows)."""
    from anki_mcp.checks.csv_structure import (
        CLOZE_HEADER_CANONICAL,
        QA_HEADER_CANONICAL,
    )

    lines = csv_text.splitlines()
    if not lines:
        return "", ["empty_input"]

    canonical_header = QA_HEADER_CANONICAL if note_type == "QA" else CLOZE_HEADER_CANONICAL
    expected_cols = 7 if note_type == "QA" else 6

    output_lines = [canonical_header]
    all_fixes: list[str] = []

    # Check if first line was header
    start_idx = 0
    first_line = lines[0].strip()
    if (
        "Enunciado" in first_line
        or "Sentença" in first_line
        or "Resposta" in first_line
        or "Notas Adicionais" in first_line
    ):
        start_idx = 1
        if first_line != canonical_header:
            all_fixes.append("standardized_header")
    else:
        all_fixes.append("inserted_canonical_header")

    # Process data lines
    row_num = 1
    for raw_line in lines[start_idx:]:
        # Only the line terminator is removed: field content is never stripped (M3).
        raw_line = raw_line.rstrip("\r\n")
        if not raw_line.strip():
            continue
        fixed_line, line_fixes = auto_fix_csv_line(
            raw_line,
            note_type,
            expected_columns=expected_cols,
        )
        output_lines.append(fixed_line)
        if line_fixes:
            all_fixes.append(f"row_{row_num}: {', '.join(line_fixes)}")
        row_num += 1

    return "\n".join(output_lines), all_fixes
