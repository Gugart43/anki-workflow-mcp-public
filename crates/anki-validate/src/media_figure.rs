use std::sync::LazyLock;

use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

static EXTRACTOR_WRAPPER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)</?(?:div|span)\b[^>]*(?:statdx-fig-body|anki-fig-title|table-title|table-subinfo|arrow-pill)[^>]*>",
    )
    .expect("valid extractor wrapper regex")
});

static BASE64_IMG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)<img\b[^>]*src=["']data:image/[^"']+["'][^>]*>"#)
        .expect("valid base64 img regex")
});

static TABLE_SUBINFO_TYPE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)<small>\s*Tabela\s*/\s*Quadro\s+estruturado\s*</small>")
        .expect("valid table subinfo type regex")
});

static TABLE_SUBINFO_DIM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)<small>\s*\d+\s*linhas?\s*[x×]\s*\d+\s*colunas?\s*</small>")
        .expect("valid table subinfo dim regex")
});

static WHITESPACE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+").expect("valid whitespace regex"));

static HTML_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<[^>]+>").expect("valid html tag regex"));

fn default_item_type() -> String {
    "figure".to_string()
}

fn semantic_style_class(style_key: &str) -> Option<&'static str> {
    match style_key {
        "clinical" | "figure" => Some("anki-figure"),
        "table" | "quadro" => Some("anki-figure anki-table-figure"),
        _ => None,
    }
}

fn html_escape_attr(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn clean_extractor_caption(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let s = BASE64_IMG_RE.replace_all(text, "");
    let s = EXTRACTOR_WRAPPER_RE.replace_all(&s, " ");
    let s = TABLE_SUBINFO_TYPE_RE.replace_all(&s, "");
    let s = TABLE_SUBINFO_DIM_RE.replace_all(&s, "");
    let s = WHITESPACE_RE.replace_all(&s, " ");
    s.trim().to_string()
}

fn clean_figure_text(text: &str) -> String {
    crate::sanitize::sanitize_field(&clean_extractor_caption(text), false, false).0
}

fn safe_figure_filename(filename: &str) -> bool {
    crate::html_security::safe_img_src(filename)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MediaFigure {
    pub filename: String,
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub context_link: String,
    #[serde(default = "default_item_type")]
    pub item_type: String,
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub caption_style: String,
}

impl MediaFigure {
    pub fn render_html(&self) -> String {
        let fn_trimmed = self.filename.trim();
        if fn_trimmed.is_empty() || !safe_figure_filename(fn_trimmed) {
            return String::new();
        }

        let raw_cap = clean_figure_text(&self.caption);
        let title_clean = clean_figure_text(&self.title);
        let ctx_clean = clean_figure_text(&self.context_link);

        let raw_cap_lower = raw_cap.to_lowercase();
        let mut cap_parts: Vec<String> = Vec::new();
        if !title_clean.is_empty() && !raw_cap_lower.contains(&title_clean.to_lowercase()) {
            cap_parts.push(format!("<b>{title_clean}:</b>"));
        }
        if !raw_cap.is_empty() {
            cap_parts.push(raw_cap);
        }
        if !ctx_clean.is_empty() && !raw_cap_lower.contains(&ctx_clean.to_lowercase()) {
            cap_parts.push(format!("<i>({ctx_clean})</i>"));
        }
        let cap = cap_parts.join(" ").trim().to_string();

        let clean_alt = HTML_TAG_RE.replace_all(&cap, "");
        let escaped_alt = crate::sanitize::escape_attribute_value(clean_alt.trim());
        let alt_attr = format!(r#" alt="{escaped_alt}""#);

        let style_key = self.style.trim().to_lowercase();
        let fig_attr = if style_key.is_empty() {
            if self.item_type == "table" {
                r#" class="anki-figure anki-table-figure""#.to_string()
            } else {
                String::new()
            }
        } else if let Some(cls) = semantic_style_class(&style_key) {
            format!(r#" class="{cls}""#)
        } else {
            String::new()
        };

        let cap_tag = if cap.is_empty() {
            String::new()
        } else {
            format!("<figcaption>{cap}</figcaption>")
        };

        let escaped_fn = html_escape_attr(fn_trimmed);
        format!(r#"<figure{fig_attr}><img src="{escaped_fn}"{alt_attr}>{cap_tag}</figure>"#)
    }
}

pub fn render_media_figure(fig: &MediaFigure) -> String {
    fig.render_html()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn figure_with_filename(filename: &str) -> MediaFigure {
        MediaFigure {
            filename: filename.to_string(),
            caption: "Legenda".to_string(),
            title: String::new(),
            context_link: String::new(),
            item_type: "figure".to_string(),
            style: String::new(),
            caption_style: String::new(),
        }
    }

    #[test]
    fn empty_or_whitespace_filename_returns_empty() {
        let fig = MediaFigure {
            filename: "   \t\n ".to_string(),
            caption: "A caption".to_string(),
            title: "Title".to_string(),
            context_link: String::new(),
            item_type: "figure".to_string(),
            style: String::new(),
            caption_style: String::new(),
        };
        assert_eq!(render_media_figure(&fig), "");
    }

    #[test]
    fn clean_extractor_caption_removes_wrappers_base64_and_subinfo() {
        assert_eq!(clean_extractor_caption(""), "");

        let raw = r#"<div class="statdx-fig-body"><img src="data:image/png;base64,AAAA">  <span class="arrow-pill">Hallmark</span>   finding <small>Tabela / Quadro estruturado</small> <small>4 linhas × 3 colunas</small></div>"#;
        assert_eq!(
            clean_extractor_caption(raw),
            "Hallmark</span> finding </div>"
        );
    }

    #[test]
    fn render_media_figure_escapes_alt_dedups_title_and_maps_styles() {
        let fig = MediaFigure {
            filename: " fig_01.png ".to_string(),
            caption: r#"Shows "A" & 'B' <test>"#.to_string(),
            title: "Figure 1".to_string(),
            context_link: "Section 2".to_string(),
            item_type: "figure".to_string(),
            style: "Clinical".to_string(),
            caption_style: "font-size: 90%".to_string(),
        };
        let rendered = render_media_figure(&fig);
        assert_eq!(
            rendered,
            r#"<figure class="anki-figure"><img src="fig_01.png" alt="Figure 1: Shows &quot;A&quot; &amp; &#x27;B&#x27; &lt;test&gt; (Section 2)"><figcaption><b>Figure 1:</b> Shows "A" &amp; 'B' &lt;test&gt; <i>(Section 2)</i></figcaption></figure>"#
        );

        let table_fig = MediaFigure {
            filename: "tbl.png".to_string(),
            caption: "Summary of Table 1".to_string(),
            title: "table 1".to_string(),
            context_link: String::new(),
            item_type: "table".to_string(),
            style: String::new(),
            caption_style: String::new(),
        };
        assert_eq!(
            render_media_figure(&table_fig),
            r#"<figure class="anki-figure anki-table-figure"><img src="tbl.png" alt="Summary of Table 1"><figcaption>Summary of Table 1</figcaption></figure>"#
        );
    }

    #[test]
    fn render_media_figure_rejects_unsafe_filenames() {
        for filename in [
            "a\"b.png",
            "a&b<c>'d.png",
            "https://example.invalid/x.png",
            "data:image/png;base64,AAAA",
            "javascript:alert(1).png",
            "../x.png",
            "dir/x.png",
            "diag 1.png",
        ] {
            assert_eq!(render_media_figure(&figure_with_filename(filename)), "");
        }
    }

    #[test]
    fn render_media_figure_sanitizes_text_drops_css_and_preserves_entities() {
        let mut fig = figure_with_filename("x.png");
        fig.caption = r#"<b onclick="alert(1)">Legenda</b><script>alert(2)</script>"#.to_string();
        fig.title = "T<script>x</script>".to_string();
        fig.context_link = r#"<i onmouseover="x">Ctx</i>"#.to_string();
        fig.style = r#"x" onload="y"#.to_string();
        fig.caption_style = r#"p" onmouseover="q"#.to_string();
        let rendered = render_media_figure(&fig);
        assert!(!rendered.contains("<script"));
        assert!(!rendered.contains("onclick"));
        assert!(!rendered.contains("onmouseover"));
        assert!(!rendered.contains("onload"));
        assert!(!rendered.contains("style="));
        assert!(rendered.contains("&lt;script&gt;"));
        assert!(rendered.contains("<b>Legenda</b>"));

        let mut entities = figure_with_filename("x.png");
        entities.caption = r#"A &amp; B &copy; &#169; "C""#.to_string();
        let rendered = render_media_figure(&entities);
        assert!(rendered.contains(r#"alt="A &amp; B &copy; &#169; &quot;C&quot;""#));
        assert!(!rendered.contains("&amp;amp;"));
        assert!(!rendered.contains("&amp;copy;"));

        let ambiguous = MediaFigure {
            caption: "<!--><img src=x onerror=alert(1)>-->".to_string(),
            ..figure_with_filename("x.png")
        };
        let rendered = render_media_figure(&ambiguous);
        assert!(!rendered.contains("onerror"));
        assert!(rendered.contains("&lt;img src=&quot;x&quot;&gt;"));
    }
}
