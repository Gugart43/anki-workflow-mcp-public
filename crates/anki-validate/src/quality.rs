//! Source-grounded information quality gate (`prepare_quality` / `evaluate_quality`).
//!
//! Validates structural/heuristic batch health via `review_batch_information`,
//! enforces a deterministic source -> obligation -> binding -> evidence graph,
//! computes a review-independent `snapshot_hash` via `compute_receipt_v1`,
//! and verifies per-retrieval editorial attestations without ever claiming
//! clinical correctness or export authorization.

use anki_domain::{Diagnostic, Severity, canonical_csv_text, compute_receipt_v1};
use anki_parser::{find_cloze_spans, iter_data_lines, py_is_blank, split_row};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::{BatchInformationReview, review_batch_information};

pub const QUALITY_SCHEMA_VERSION: &str = "quality_v1";
const OWNER_SKILL: &str = "anki-post-curator";

/// Validation mode for quality checks: `Quick` for lightweight structural/HTML checks,
/// or `Strict` for full source grounding and editorial review checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum QualityMode {
    #[serde(alias = "Quick", alias = "QUICK")]
    Quick,
    #[default]
    #[serde(alias = "Strict", alias = "STRICT")]
    Strict,
}

impl QualityMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Quick => "quick",
            Self::Strict => "strict",
        }
    }
}

impl std::fmt::Display for QualityMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QualityPrepareInput {
    pub qa_csv: String,
    pub cloze_csv: String,
    #[serde(default)]
    pub mode: QualityMode,
    #[serde(default)]
    pub sources: Vec<QualitySource>,
    #[serde(default)]
    pub obligations: Vec<QualityObligation>,
    #[serde(default)]
    pub bindings: Vec<QualityBinding>,
}

pub struct QualityRequestRef<'a> {
    pub qa_csv: &'a str,
    pub cloze_csv: &'a str,
    pub mode: QualityMode,
    pub sources: &'a [QualitySource],
    pub obligations: &'a [QualityObligation],
    pub bindings: &'a [QualityBinding],
    pub reviews: Option<&'a [QualityReview]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QualityInput {
    pub qa_csv: String,
    pub cloze_csv: String,
    #[serde(default)]
    pub mode: QualityMode,
    #[serde(default)]
    pub sources: Vec<QualitySource>,
    #[serde(default)]
    pub obligations: Vec<QualityObligation>,
    #[serde(default)]
    pub bindings: Vec<QualityBinding>,
    #[serde(default)]
    pub reviews: Vec<QualityReview>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QualitySource {
    pub id: String,
    pub title: String,
    pub version: String,
    pub locator: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QualityObligation {
    pub id: String,
    pub description: String,
    pub source_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QualityBinding {
    pub note_type: String,
    pub source_row: usize,
    #[serde(default)]
    pub cloze_index: Option<usize>,
    pub obligation_ids: Vec<String>,
    pub evidence: Vec<QualityEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QualityEvidence {
    pub source_id: String,
    pub quote: String,
    pub locator: String,
    pub scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QualityDimensions {
    pub source_fidelity: bool,
    pub atomic_retrieval: bool,
    pub context_sufficient: bool,
    pub no_answer_leak: bool,
    pub clinically_relevant: bool,
    pub notes_appropriate: bool,
    pub media_appropriate: bool,
}

impl QualityDimensions {
    fn false_dimension_names(&self) -> Vec<&'static str> {
        let mut failed = Vec::new();
        if !self.source_fidelity {
            failed.push("source_fidelity");
        }
        if !self.atomic_retrieval {
            failed.push("atomic_retrieval");
        }
        if !self.context_sufficient {
            failed.push("context_sufficient");
        }
        if !self.no_answer_leak {
            failed.push("no_answer_leak");
        }
        if !self.clinically_relevant {
            failed.push("clinically_relevant");
        }
        if !self.notes_appropriate {
            failed.push("notes_appropriate");
        }
        if !self.media_appropriate {
            failed.push("media_appropriate");
        }
        failed
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QualityReview {
    pub note_type: String,
    pub source_row: usize,
    #[serde(default)]
    pub cloze_index: Option<usize>,
    pub snapshot_hash: String,
    pub reviewer: String,
    pub verdict: String,
    pub rationale: String,
    pub dimensions: QualityDimensions,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct QualityReport {
    pub schema_version: String,
    pub mode: String,
    pub snapshot_hash: String,
    pub content_hash: String,
    /// Valor aceito pelo argumento `receipt_hash` de
    /// `export_reviewed_files`: exatamente
    /// `anki_domain::compute_receipt_v1(qa_csv, cloze_csv).into_inner()`
    /// (a mesma função que produz `content_hash`, que é mantido por
    /// compatibilidade do relatório).
    pub receipt_hash: String,
    pub verdict: String,
    pub clinical_correctness_certified: bool,
    pub export_authorized: bool,
    pub retrieval_count: usize,
    pub reviewed_count: usize,
    pub obligation_count: usize,
    pub covered_obligation_count: usize,
    pub diagnostics: Vec<Diagnostic>,
    /// Canal consultivo: agregado verbatim dos diagnósticos do namespace `NOTE`
    /// (`review.cards[].diagnostics`), ordenado e deduplicado. NÃO participa do
    /// cálculo de `verdict` — avisos de nota continuam apenas consultivos.
    pub notes_diagnostics: Vec<Diagnostic>,
    pub guidance: Vec<String>,
    pub review: BatchInformationReview,
}

#[derive(Serialize)]
struct SnapshotPayload<'a> {
    schema_version: &'static str,
    qa_csv: String,
    cloze_csv: String,
    sources: &'a [QualitySource],
    obligations: &'a [QualityObligation],
    bindings: &'a [QualityBinding],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum NoteTypeTag {
    Qa,
    Cl,
}

impl NoteTypeTag {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Qa => "QA",
            Self::Cl => "CL",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct RetrievalKey {
    note_type: NoteTypeTag,
    source_row: usize,
    cloze_index: Option<usize>,
}

impl RetrievalKey {
    fn label(self) -> String {
        match self.cloze_index {
            Some(idx) => format!("{}:row{}:c{idx}", self.note_type.as_str(), self.source_row),
            None => format!("{}:row{}", self.note_type.as_str(), self.source_row),
        }
    }
}

fn parse_retrieval_key(
    note_type: &str,
    source_row: usize,
    cloze_index: Option<usize>,
) -> Result<RetrievalKey, String> {
    if source_row < 2 {
        return Err(format!(
            "source_row {source_row} is invalid (CSV header is line 1; data rows start at 2)"
        ));
    }
    match note_type {
        "QA" => {
            if let Some(idx) = cloze_index {
                Err(format!(
                    "QA address at row {source_row} must have cloze_index = null, got {idx}"
                ))
            } else {
                Ok(RetrievalKey {
                    note_type: NoteTypeTag::Qa,
                    source_row,
                    cloze_index: None,
                })
            }
        }
        "CL" => match cloze_index {
            Some(idx) if idx >= 1 => Ok(RetrievalKey {
                note_type: NoteTypeTag::Cl,
                source_row,
                cloze_index: Some(idx),
            }),
            Some(0) => Err(format!(
                "CL address at row {source_row} has invalid cloze_index 0 (must be >= 1)"
            )),
            _ => Err(format!(
                "CL address at row {source_row} requires an explicit cloze_index >= 1"
            )),
        },
        other => Err(format!(
            "Invalid note_type '{other}' (expected literal 'QA' or 'CL')"
        )),
    }
}

fn normalize_crlf_only(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// Campos relevantes de um card no CSV de origem, usados para conferir
/// evidências `scope="notes"` e `scope="context"` contra o próprio card.
#[derive(Debug, Clone)]
struct CardFieldText {
    context: String,
    notes: String,
}

/// Mapeia `(tipo de nota, linha de origem)` para o texto bruto dos campos do card.
/// Linhas estruturalmente inválidas são ignoradas: elas já produzem diagnóstico
/// estrutural próprio e não podem fornecer um campo confiável.
fn collect_card_field_text(
    qa_csv: &str,
    cloze_csv: &str,
) -> BTreeMap<(NoteTypeTag, usize), CardFieldText> {
    let mut map = BTreeMap::new();
    for (row, line) in iter_data_lines(qa_csv) {
        let split = split_row(line, 7);
        if !split.structural_ok {
            continue;
        }
        map.insert(
            (NoteTypeTag::Qa, row.get()),
            CardFieldText {
                context: split.cols.first().map_or_else(String::new, String::clone),
                notes: split.cols.get(3).map_or_else(String::new, String::clone),
            },
        );
    }
    for (row, line) in iter_data_lines(cloze_csv) {
        let split = split_row(line, 6);
        if !split.structural_ok {
            continue;
        }
        map.insert(
            (NoteTypeTag::Cl, row.get()),
            CardFieldText {
                context: split.cols.first().map_or_else(String::new, String::clone),
                notes: split.cols.get(1).map_or_else(String::new, String::clone),
            },
        );
    }
    map
}

/// Verifica se `quote` ocorre no campo de texto do card, aceitando tanto o HTML
/// bruto (CRLF normalizado) quanto o texto visível — notas compiladas carregam
/// markup legítimo (`<b>`, `<section class="anki-list">`) que não deve punir a citação.
fn quote_occurs_in_field(field_text: &str, quote: &str) -> bool {
    let norm_field = normalize_crlf_only(field_text);
    let norm_quote = normalize_crlf_only(quote);
    if py_is_blank(&norm_quote) {
        return false;
    }
    if norm_field.contains(&norm_quote) {
        return true;
    }
    let visible_quote = crate::html_text::html_to_visible_text(&norm_quote);
    if py_is_blank(&visible_quote) {
        return false;
    }
    crate::html_text::html_to_visible_text(&norm_field).contains(&visible_quote)
}

/// Agregado consultivo completo dos diagnósticos do namespace `NOTE` presentes em
/// `review.cards[].diagnostics`, preservados verbatim (severidade, owner_skill,
/// suggestion) e deduplicados. NÃO participa do cálculo de `verdict`: avisos de
/// nota continuam consultivos (ver `docs/information-quality.md`).
///
/// A chave de deduplicação inclui a identidade do cartão (`note_type`,
/// `source_row`): `source_row` é único apenas dentro de cada CSV, de modo que um
/// cartão QA e um Cloze de mesma linha são cartões distintos e não podem colapsar
/// um no outro. O mesmo diagnóstico replicado por vários índices Cloze do mesmo
/// cartão continua colapsado.
fn collect_notes_diagnostics(review: &BatchInformationReview) -> Vec<Diagnostic> {
    let mut seen: BTreeSet<(&'static str, usize, String, String, Option<String>)> = BTreeSet::new();
    let mut collected: Vec<(&'static str, usize, Diagnostic)> = Vec::new();
    for card in &review.cards {
        for d in &card.diagnostics {
            if d.code.namespace() != "NOTE" {
                continue;
            }
            let key = (
                card.note_type,
                card.source_row,
                d.code.as_str().to_owned(),
                d.message.clone(),
                d.field.clone(),
            );
            if !seen.insert(key) {
                continue;
            }
            let mut diag = d.clone();
            if diag.row.is_none() {
                diag = diag.with_row(card.source_row);
            }
            collected.push((card.note_type, card.source_row, diag));
        }
    }
    collected.sort_by(|(a_type, a_row, a), (b_type, b_row, b)| {
        (
            a_type,
            a_row,
            a.code.as_str(),
            a.message.as_str(),
            a.field.as_deref(),
        )
            .cmp(&(
                b_type,
                b_row,
                b.code.as_str(),
                b.message.as_str(),
                b.field.as_deref(),
            ))
    });
    collected.into_iter().map(|(_, _, diag)| diag).collect()
}

/// Normalização de CSV exclusiva do `snapshot_hash`: além de CRLF -> LF
/// (`canonical_csv_text`), remove espaço/tab à direita de cada linha e newlines
/// ou linhas em branco finais. Sem isso, ruído puramente de formatação
/// (newline final, linha em branco extra, espaço à direita) mudava o
/// `snapshot_hash` e invalidava reviews legítimas com `STALE_REVIEW_SNAPSHOT`.
///
/// `anki_domain::canonical_csv_text` e `anki_domain::compute_receipt_v1` NÃO
/// são alterados: eles são contrato do receipt já gravado (`content_hash` /
/// `receipt_hash` distinguem, de propósito, o byte exato revisado).
fn canonical_csv_for_snapshot(text: &str) -> String {
    canonical_csv_text(text)
        .split('\n')
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_owned()
}

fn compute_snapshot_hash(req: &QualityRequestRef<'_>) -> String {
    let mut canonical_sources = req.sources.to_vec();
    canonical_sources.sort();

    let mut canonical_obligations: Vec<QualityObligation> = req
        .obligations
        .iter()
        .map(|obl| {
            let mut obl = obl.clone();
            obl.source_ids.sort();
            obl
        })
        .collect();
    canonical_obligations.sort();

    let mut canonical_bindings: Vec<QualityBinding> = req
        .bindings
        .iter()
        .map(|b| {
            let mut b = b.clone();
            b.obligation_ids.sort();
            b.evidence.sort();
            b
        })
        .collect();
    canonical_bindings.sort();

    let payload = SnapshotPayload {
        schema_version: QUALITY_SCHEMA_VERSION,
        qa_csv: canonical_csv_for_snapshot(req.qa_csv),
        cloze_csv: canonical_csv_for_snapshot(req.cloze_csv),
        sources: &canonical_sources,
        obligations: &canonical_obligations,
        bindings: &canonical_bindings,
    };
    let canonical_json =
        serde_json::to_string(&payload).expect("QualityInput types are always JSON-serializable");
    compute_receipt_v1("anki-quality-v1", &canonical_json).into_inner()
}

fn has_unclosed_cloze_marker(sentence: &str) -> bool {
    let spans = find_cloze_spans(sentence);
    // Percorre offsets de BYTE (as mesmas unidades de `ClozeSpan::start/end`) para não
    // confundir índices de `char` com offsets: em português, um acento antes do marcador
    // deslocava a comparação e marcava sentenças válidas como malformadas.
    for (offset, _) in sentence.char_indices() {
        let Some(rest) = sentence.get(offset..) else {
            continue;
        };
        if !rest.starts_with("{{c") {
            continue;
        }
        // `rest` começa com ASCII, então `rest[3..]` está em fronteira de caractere.
        let has_index = rest[3..].chars().next().is_some_and(|c| c.is_ascii_digit());
        if has_index && !spans.iter().any(|s| offset >= s.start && offset < s.end) {
            return true;
        }
    }
    false
}

fn diag_critical(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::from_static_code(code, Severity::Critical, OWNER_SKILL, message)
}

fn diag_warn(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::from_static_code(code, Severity::Warn, OWNER_SKILL, message)
}

fn check_batch_structural_and_card_criticals(
    qa_csv: &str,
    cloze_csv: &str,
    review: &BatchInformationReview,
    notes_diagnostics: &[Diagnostic],
    diagnostics: &mut Vec<Diagnostic>,
) -> BTreeSet<RetrievalKey> {
    for d in &review.diagnostics {
        if d.severity == Severity::Critical {
            let mut qd = diag_critical(
                "QUALITY.BATCH_CRITICAL",
                format!("Critical batch diagnostic [{}]: {}", d.code, d.message),
            )
            .with_cause_code(d.code.as_str());
            if let Some(row) = d.row {
                qd = qd.with_row(row);
            }
            if let Some(field) = &d.field {
                qd = qd.with_field(field.clone());
            }
            if let Some(suggestion) = &d.suggestion {
                qd = qd.with_suggestion(suggestion.clone());
            }
            diagnostics.push(qd);
        }
    }

    // Criticals de nota são promovidos UMA vez a partir do agregado já
    // deduplicado (uma nota Cloze com N índices não gera N cópias).
    for d in notes_diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Critical)
    {
        let mut qd = diag_critical(
            "QUALITY.CARD_CRITICAL",
            format!("Critical card diagnostic [{}]: {}", d.code, d.message),
        )
        .with_cause_code(d.code.as_str());
        if let Some(row) = d.row {
            qd = qd.with_row(row);
        }
        if let Some(field) = &d.field {
            qd = qd.with_field(field.clone());
        }
        if let Some(suggestion) = &d.suggestion {
            qd = qd.with_suggestion(suggestion.clone());
        }
        diagnostics.push(qd);
    }

    let mut expected_retrievals = BTreeSet::new();
    for card in &review.cards {
        for d in &card.diagnostics {
            // NOTE.* já foi promovido acima via notes_diagnostics (uma vez só).
            if d.code.namespace() == "NOTE" {
                continue;
            }
            if d.severity == Severity::Critical {
                let mut qd = diag_critical(
                    "QUALITY.CARD_CRITICAL",
                    format!("Critical card diagnostic [{}]: {}", d.code, d.message),
                )
                .with_row(card.source_row)
                .with_cause_code(d.code.as_str());
                if let Some(field) = &d.field {
                    qd = qd.with_field(field.clone());
                }
                if let Some(suggestion) = &d.suggestion {
                    qd = qd.with_suggestion(suggestion.clone());
                }
                diagnostics.push(qd);
            }
        }

        match card.note_type {
            "QA" => {
                if card.cloze_index.is_none() {
                    expected_retrievals.insert(RetrievalKey {
                        note_type: NoteTypeTag::Qa,
                        source_row: card.source_row,
                        cloze_index: None,
                    });
                }
            }
            "CL" => {
                if let Some(idx) = card.cloze_index.filter(|&i| i >= 1) {
                    expected_retrievals.insert(RetrievalKey {
                        note_type: NoteTypeTag::Cl,
                        source_row: card.source_row,
                        cloze_index: Some(idx),
                    });
                } else {
                    diagnostics.push(
                        diag_critical(
                            "QUALITY.MALFORMED_CLOZE",
                            format!(
                                "Cloze row {} has no valid {{cN::...}} index and cannot pass",
                                card.source_row
                            ),
                        )
                        .with_row(card.source_row)
                        .with_field("Sentença"),
                    );
                }
            }
            _ => {}
        }
    }

    for (row, line) in iter_data_lines(qa_csv) {
        let split = split_row(line, 7);
        if split.structural_ok {
            let prompt = split.cols.first().map_or("", String::as_str);
            let answer = split.cols.get(1).map_or("", String::as_str);
            if py_is_blank(prompt) || py_is_blank(answer) {
                diagnostics.push(
                    diag_critical(
                        "QUALITY.MALFORMED_QA",
                        format!("QA row {row} has blank Enunciado or Resposta"),
                    )
                    .with_row(row),
                );
            }
        }
    }

    for (row, line) in iter_data_lines(cloze_csv) {
        let split = split_row(line, 6);
        if split.structural_ok {
            let sentence = split.cols.first().map_or("", String::as_str);
            if has_unclosed_cloze_marker(sentence) {
                diagnostics.push(
                    diag_critical(
                        "QUALITY.MALFORMED_CLOZE",
                        format!("Cloze row {row} contains an unclosed or malformed cloze marker"),
                    )
                    .with_row(row)
                    .with_field("Sentença"),
                );
            }
        }
    }

    expected_retrievals
}

fn validate_sources<'a>(
    sources: &'a [QualitySource],
    diagnostics: &mut Vec<Diagnostic>,
) -> BTreeMap<&'a str, &'a QualitySource> {
    let mut source_map = BTreeMap::new();
    for (idx, src) in sources.iter().enumerate() {
        if py_is_blank(&src.id) {
            diagnostics.push(diag_critical(
                "QUALITY.INVALID_SOURCE_ID",
                format!("Source at index {idx} has a blank id"),
            ));
        } else if source_map.insert(src.id.as_str(), src).is_some() {
            diagnostics.push(diag_critical(
                "QUALITY.DUPLICATE_SOURCE_ID",
                format!("Duplicate source id '{}'", src.id),
            ));
        }

        if py_is_blank(&src.title)
            || py_is_blank(&src.version)
            || py_is_blank(&src.locator)
            || py_is_blank(&src.text)
        {
            diagnostics.push(diag_warn(
                "QUALITY.INCOMPLETE_SOURCE",
                format!(
                    "Source '{}' has blank title, version, locator, or text",
                    src.id
                ),
            ));
        }
    }
    source_map
}

fn validate_obligations<'a>(
    obligations: &'a [QualityObligation],
    source_map: &BTreeMap<&'a str, &'a QualitySource>,
    diagnostics: &mut Vec<Diagnostic>,
) -> BTreeMap<&'a str, &'a QualityObligation> {
    if obligations.is_empty() {
        diagnostics.push(diag_warn(
            "QUALITY.NO_OBLIGATIONS",
            "Quality obligations list is empty; at least one sourced obligation is required",
        ));
    }

    let mut obligation_map = BTreeMap::new();
    for (idx, obl) in obligations.iter().enumerate() {
        if py_is_blank(&obl.id) {
            diagnostics.push(diag_critical(
                "QUALITY.INVALID_OBLIGATION_ID",
                format!("Obligation at index {idx} has a blank id"),
            ));
        } else if obligation_map.insert(obl.id.as_str(), obl).is_some() {
            diagnostics.push(diag_critical(
                "QUALITY.DUPLICATE_OBLIGATION_ID",
                format!("Duplicate obligation id '{}'", obl.id),
            ));
        }

        if py_is_blank(&obl.description) {
            diagnostics.push(diag_warn(
                "QUALITY.INCOMPLETE_OBLIGATION",
                format!("Obligation '{}' has blank description", obl.id),
            ));
        }

        if obl.source_ids.is_empty() {
            diagnostics.push(diag_warn(
                "QUALITY.OBLIGATION_NO_SOURCES",
                format!("Obligation '{}' cites no source_ids", obl.id),
            ));
        }

        for sid in &obl.source_ids {
            if py_is_blank(sid) || !source_map.contains_key(sid.as_str()) {
                diagnostics.push(diag_critical(
                    "QUALITY.ORPHAN_SOURCE_REF",
                    format!(
                        "Obligation '{}' references unknown or blank source_id '{}'",
                        obl.id, sid
                    ),
                ));
            }
        }
    }
    obligation_map
}

fn validate_bindings<'a>(
    bindings: &'a [QualityBinding],
    expected_retrievals: &BTreeSet<RetrievalKey>,
    source_map: &BTreeMap<&'a str, &'a QualitySource>,
    obligation_map: &BTreeMap<&'a str, &'a QualityObligation>,
    card_field_text: &BTreeMap<(NoteTypeTag, usize), CardFieldText>,
    diagnostics: &mut Vec<Diagnostic>,
) -> BTreeSet<&'a str> {
    let mut seen_bindings = BTreeSet::new();
    let mut covered_obligations = BTreeSet::new();

    for (idx, binding) in bindings.iter().enumerate() {
        let parsed_key =
            parse_retrieval_key(&binding.note_type, binding.source_row, binding.cloze_index);
        let addr_label = match &parsed_key {
            Ok(key) => {
                if !seen_bindings.insert(*key) {
                    diagnostics.push(
                        diag_critical(
                            "QUALITY.DUPLICATE_BINDING",
                            format!("Duplicate binding for retrieval {}", key.label()),
                        )
                        .with_row(binding.source_row),
                    );
                } else if !expected_retrievals.contains(key) {
                    diagnostics.push(
                        diag_critical(
                            "QUALITY.ORPHAN_BINDING",
                            format!(
                                "Binding {} does not match any retrieval in CSV inputs",
                                key.label()
                            ),
                        )
                        .with_row(binding.source_row),
                    );
                }
                key.label()
            }
            Err(reason) => {
                diagnostics.push(
                    diag_critical(
                        "QUALITY.INVALID_BINDING_ADDRESS",
                        format!("Binding[{idx}] invalid address: {reason}"),
                    )
                    .with_row(binding.source_row),
                );
                format!("binding[{idx}]")
            }
        };

        if binding.obligation_ids.is_empty() {
            diagnostics.push(
                diag_warn(
                    "QUALITY.BINDING_NO_OBLIGATIONS",
                    format!("Binding {addr_label} cites no obligation_ids"),
                )
                .with_row(binding.source_row),
            );
        }

        for oid in &binding.obligation_ids {
            if py_is_blank(oid) || !obligation_map.contains_key(oid.as_str()) {
                diagnostics.push(
                    diag_critical(
                        "QUALITY.ORPHAN_OBLIGATION_REF",
                        format!(
                            "Binding {addr_label} references unknown or blank obligation_id '{oid}'"
                        ),
                    )
                    .with_row(binding.source_row),
                );
            } else {
                covered_obligations.insert(oid.as_str());
            }
        }

        if binding.evidence.is_empty() {
            diagnostics.push(
                diag_warn(
                    "QUALITY.MISSING_EVIDENCE",
                    format!("Binding {addr_label} has no evidence items"),
                )
                .with_row(binding.source_row),
            );
        }

        let mut has_valid_retrieval_evidence = false;
        let mut retrieval_evidence_sources: BTreeSet<&str> = BTreeSet::new();

        for (ev_idx, ev) in binding.evidence.iter().enumerate() {
            let valid_scope = matches!(ev.scope.as_str(), "retrieval" | "context" | "notes");
            if !valid_scope {
                diagnostics.push(
                    diag_critical(
                        "QUALITY.INVALID_EVIDENCE_SCOPE",
                        format!(
                            "Binding {addr_label} evidence[{ev_idx}] has invalid scope '{}' (expected retrieval/context/notes)",
                            ev.scope
                        ),
                    )
                    .with_row(binding.source_row),
                );
            }

            let src_opt = if py_is_blank(&ev.source_id) {
                None
            } else {
                source_map.get(ev.source_id.as_str()).copied()
            };
            if src_opt.is_none() {
                diagnostics.push(
                    diag_critical(
                        "QUALITY.ORPHAN_EVIDENCE_SOURCE",
                        format!(
                            "Binding {addr_label} evidence[{ev_idx}] references unknown or blank source_id '{}'",
                            ev.source_id
                        ),
                    )
                    .with_row(binding.source_row),
                );
            }

            let locator_ok = !py_is_blank(&ev.locator);
            if !locator_ok {
                diagnostics.push(
                    diag_warn(
                        "QUALITY.INCOMPLETE_EVIDENCE",
                        format!("Binding {addr_label} evidence[{ev_idx}] has blank locator"),
                    )
                    .with_row(binding.source_row),
                );
            }

            let quote_blank = py_is_blank(&ev.quote);
            let mut quote_matched = false;
            if quote_blank {
                diagnostics.push(
                    diag_warn(
                        "QUALITY.INCOMPLETE_EVIDENCE",
                        format!("Binding {addr_label} evidence[{ev_idx}] has blank quote"),
                    )
                    .with_row(binding.source_row),
                );
            } else if let Some(src) = src_opt {
                let norm_src = normalize_crlf_only(&src.text);
                let norm_quote = normalize_crlf_only(&ev.quote);
                if norm_src.contains(&norm_quote) {
                    quote_matched = true;
                } else {
                    diagnostics.push(
                        diag_critical(
                            "QUALITY.EVIDENCE_QUOTE_NOT_FOUND",
                            format!(
                                "Binding {addr_label} evidence[{ev_idx}] quote is not an exact substring of source '{}'",
                                src.id
                            ),
                        )
                        .with_row(binding.source_row),
                    );
                }
            }

            if valid_scope
                && ev.scope == "retrieval"
                && locator_ok
                && quote_matched
                && let Some(src) = src_opt
            {
                has_valid_retrieval_evidence = true;
                retrieval_evidence_sources.insert(src.id.as_str());
            }

            // Evidências de campo só são avaliadas quando o campo é localizável no
            // CSV: linhas estruturalmente inválidas e bindings órfãos já recebem o
            // diagnóstico estrutural próprio e não podem afirmar ausência no campo.
            if !quote_blank
                && let Ok(key) = &parsed_key
                && let Some(fields) = card_field_text.get(&(key.note_type, key.source_row))
            {
                let field_check = match ev.scope.as_str() {
                    "notes" => Some((
                        &fields.notes,
                        "Notas Adicionais",
                        "QUALITY.NOTES_EVIDENCE_QUOTE_NOT_FOUND",
                    )),
                    "context" => Some((
                        &fields.context,
                        match key.note_type {
                            NoteTypeTag::Qa => "Enunciado",
                            NoteTypeTag::Cl => "Sentença",
                        },
                        "QUALITY.CONTEXT_EVIDENCE_QUOTE_NOT_FOUND",
                    )),
                    _ => None,
                };
                if let Some((field_text, field_name, code)) = field_check
                    && !quote_occurs_in_field(field_text, &ev.quote)
                {
                    diagnostics.push(
                        diag_critical(
                            code,
                            format!(
                                "Binding {addr_label} evidence[{ev_idx}] quote does not occur in the card's '{field_name}' field"
                            ),
                        )
                        .with_row(binding.source_row)
                        .with_field(field_name),
                    );
                }
            }
        }

        if !binding.evidence.is_empty() && !has_valid_retrieval_evidence {
            diagnostics.push(
                diag_warn(
                    "QUALITY.MISSING_RETRIEVAL_EVIDENCE",
                    format!("Binding {addr_label} has no valid scope='retrieval' evidence excerpt"),
                )
                .with_row(binding.source_row),
            );
        }

        let mut checked_req_sources: BTreeSet<&str> = BTreeSet::new();
        for oid in &binding.obligation_ids {
            if let Some(obl) = obligation_map.get(oid.as_str()) {
                for req_sid in &obl.source_ids {
                    if source_map.contains_key(req_sid.as_str())
                        && checked_req_sources.insert(req_sid.as_str())
                        && !retrieval_evidence_sources.contains(req_sid.as_str())
                    {
                        diagnostics.push(
                            diag_warn(
                                "QUALITY.MISSING_OBLIGATION_SOURCE_EVIDENCE",
                                format!(
                                    "Binding {addr_label} cites obligation '{}' requiring source '{}' without matching retrieval evidence from '{}'",
                                    obl.id, req_sid, req_sid
                                ),
                            )
                            .with_row(binding.source_row),
                        );
                    }
                }
            }
        }
    }

    for key in expected_retrievals {
        if !seen_bindings.contains(key) {
            diagnostics.push(
                diag_warn(
                    "QUALITY.MISSING_BINDING",
                    format!("Missing quality binding for retrieval {}", key.label()),
                )
                .with_row(key.source_row),
            );
        }
    }

    for obl in obligation_map.values() {
        if !covered_obligations.contains(obl.id.as_str()) {
            diagnostics.push(diag_warn(
                "QUALITY.UNCOVERED_OBLIGATION",
                format!(
                    "Obligation '{}' is not covered by any binding in the batch",
                    obl.id
                ),
            ));
        }
    }

    covered_obligations
}

fn validate_reviews(
    reviews: &[QualityReview],
    expected_retrievals: &BTreeSet<RetrievalKey>,
    snapshot_hash: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> usize {
    // Duas passadas, independentes da ordem da lista: `reviewed_count` e
    // `MISSING_REVIEW` não podem depender da posição das reviews. Antes,
    // `seen_reviews.insert` acontecia antes de validar cada review, de modo que
    // `[approve, revise]` dava `reviewed_count = 1` e `[revise, approve]` dava 0
    // para exatamente o mesmo conjunto de reviews.
    //
    // Passada 1: agrupa por `RetrievalKey`, com UM único DUPLICATE_REVIEW por
    // chave repetida e UM único ORPHAN_REVIEW por chave órfã.
    let mut parsed: Vec<(Option<RetrievalKey>, String)> = Vec::with_capacity(reviews.len());
    let mut grouped_reviews: BTreeMap<RetrievalKey, Vec<usize>> = BTreeMap::new();
    for (idx, rev) in reviews.iter().enumerate() {
        match parse_retrieval_key(&rev.note_type, rev.source_row, rev.cloze_index) {
            Ok(key) => {
                grouped_reviews.entry(key).or_default().push(idx);
                parsed.push((Some(key), key.label()));
            }
            Err(reason) => {
                diagnostics.push(
                    diag_critical(
                        "QUALITY.INVALID_REVIEW_ADDRESS",
                        format!("Review[{idx}] invalid address: {reason}"),
                    )
                    .with_row(rev.source_row),
                );
                parsed.push((None, format!("review[{idx}]")));
            }
        }
    }

    let mut addressable: BTreeSet<RetrievalKey> = BTreeSet::new();
    for (key, indices) in &grouped_reviews {
        if indices.len() > 1 {
            diagnostics.push(
                diag_critical(
                    "QUALITY.DUPLICATE_REVIEW",
                    format!(
                        "Duplicate editorial review for retrieval {} ({} reviews share the same address)",
                        key.label(),
                        indices.len()
                    ),
                )
                .with_row(reviews[indices[0]].source_row),
            );
        }
        if expected_retrievals.contains(key) {
            addressable.insert(*key);
        } else {
            diagnostics.push(
                diag_critical(
                    "QUALITY.ORPHAN_REVIEW",
                    format!(
                        "Editorial review {} does not match any retrieval in CSV inputs",
                        key.label()
                    ),
                )
                .with_row(reviews[indices[0]].source_row),
            );
        }
    }

    // Passada 2: julga cada review individualmente (diagnósticos por review) e
    // marca a chave como cumprida se QUALQUER review dela for válida.
    let mut fulfilled_reviews: BTreeSet<RetrievalKey> = BTreeSet::new();

    for (rev, (parsed_key, addr_label)) in reviews.iter().zip(&parsed) {
        let address_ok = parsed_key.is_some_and(|key| addressable.contains(&key));

        let snapshot_ok = rev.snapshot_hash == snapshot_hash;
        if !snapshot_ok {
            diagnostics.push(
                diag_critical(
                    "QUALITY.STALE_REVIEW_SNAPSHOT",
                    format!(
                        "Review {addr_label} snapshot_hash '{}' does not match current snapshot '{snapshot_hash}'",
                        rev.snapshot_hash
                    ),
                )
                .with_row(rev.source_row),
            );
        }

        let reviewer_ok = !py_is_blank(&rev.reviewer);
        if !reviewer_ok {
            diagnostics.push(
                diag_warn(
                    "QUALITY.EMPTY_REVIEWER",
                    format!("Review {addr_label} has blank reviewer"),
                )
                .with_row(rev.source_row),
            );
        }

        let rationale_ok = !py_is_blank(&rev.rationale);
        if !rationale_ok {
            diagnostics.push(
                diag_warn(
                    "QUALITY.EMPTY_RATIONALE",
                    format!("Review {addr_label} has blank rationale"),
                )
                .with_row(rev.source_row),
            );
        }

        let verdict_ok = match rev.verdict.as_str() {
            "approve" => true,
            "revise" => {
                diagnostics.push(
                    diag_critical(
                        "QUALITY.REVIEW_REVISE",
                        format!("Review {addr_label} returned verdict 'revise'"),
                    )
                    .with_row(rev.source_row),
                );
                false
            }
            other => {
                diagnostics.push(
                    diag_critical(
                        "QUALITY.INVALID_REVIEW_VERDICT",
                        format!(
                            "Review {addr_label} has invalid verdict '{other}' (expected 'approve' or 'revise')"
                        ),
                    )
                    .with_row(rev.source_row),
                );
                false
            }
        };

        let failed_dims = rev.dimensions.false_dimension_names();
        let dims_ok = failed_dims.is_empty();
        if !dims_ok {
            diagnostics.push(
                diag_critical(
                    "QUALITY.REVIEW_DIMENSION_FAILED",
                    format!(
                        "Review {addr_label} has false editorial dimension(s): {}",
                        failed_dims.join(", ")
                    ),
                )
                .with_row(rev.source_row),
            );
        }

        if address_ok
            && snapshot_ok
            && reviewer_ok
            && rationale_ok
            && verdict_ok
            && dims_ok
            && let Some(key) = parsed_key
        {
            fulfilled_reviews.insert(*key);
        }
    }

    for key in expected_retrievals {
        if !grouped_reviews.contains_key(key) {
            diagnostics.push(
                diag_warn(
                    "QUALITY.MISSING_REVIEW",
                    format!("Missing editorial review for retrieval {}", key.label()),
                )
                .with_row(key.source_row),
            );
        }
    }

    fulfilled_reviews.len()
}

fn build_guidance(mode: &str, quality_mode: QualityMode) -> Vec<String> {
    let mut guidance = vec![
        "Excerpt matching verifies literal substring inclusion only: quotes are compared against caller-supplied QualitySource.text for every scope; evidence with scope='context' is additionally required to occur in the card's 'Enunciado' (QA) or 'Sentença' (Cloze), and scope='notes' in 'Notas Adicionais' (raw HTML or visible text). It does not prove semantic entailment or clinical correctness.".to_owned(),
        "QualityReview records are self-reported editorial attestations bound to snapshot_hash, not trusted identities or server-issued export authorizations (clinical_correctness_certified and export_authorized remain false).".to_owned(),
        "Advisory length warnings (e.g., NOTE.LENGTH_WARN, CARD.TOO_LONG_*) remain non-blocking review signals in report.review.".to_owned(),
        "notes_diagnostics is the consultative aggregate of NOTES-field diagnostics (namespace NOTE) copied from review.cards[], deduplicated by card identity and diagnostic content. Note-level WARN diagnostics stay consultative: they never enter report.diagnostics and never change verdict. Note-level CRITICAL diagnostics do block, exactly as before: each one is promoted to report.diagnostics as QUALITY.CARD_CRITICAL, with cause_code preserving the original NOTE.* code and the original suggestion carried over.".to_owned(),
    ];
    if quality_mode == QualityMode::Quick {
        guidance.push(
            "Quick mode validates structural integrity and HTML security only; it does not certify editorial reviews, source grounding, or export readiness."
                .to_owned(),
        );
    } else if mode == "prepare" {
        guidance.push(
            "Prepared snapshot_hash excludes reviews; collect one current QualityReview per retrieval bound to this snapshot_hash and call evaluate_quality."
                .to_owned(),
        );
    }
    guidance
}

fn run_quality(req: &QualityRequestRef<'_>) -> QualityReport {
    let evaluate_reviews = req.reviews.is_some();
    let mode = if evaluate_reviews {
        "evaluate"
    } else {
        "prepare"
    };
    let content_hash = compute_receipt_v1(req.qa_csv, req.cloze_csv).into_inner();
    let snapshot_hash = compute_snapshot_hash(req);
    let review = review_batch_information(req.qa_csv, req.cloze_csv);
    let notes_diagnostics = collect_notes_diagnostics(&review);
    let card_field_text = collect_card_field_text(req.qa_csv, req.cloze_csv);
    let mut diagnostics = Vec::new();
    for (csv, columns) in [(req.qa_csv, 7), (req.cloze_csv, 6)] {
        for (row, line) in iter_data_lines(csv) {
            for field in split_row(line, columns).cols {
                // Limites determinísticos de campo têm diagnóstico PRÓPRIO: antes o código era
                // descartado e um campo legítimo de 17.007 bytes saía como "unsafe HTML".
                if let Some(code) = crate::html_security::html_field_limit_violation(&field) {
                    diagnostics.push(
                        diag_critical(
                            code,
                            crate::html_security::html_field_limit_message(code, &field),
                        )
                        .with_row(row),
                    );
                    continue;
                }
                if crate::html_security::has_unsafe_html(&field) {
                    diagnostics.push(
                        diag_critical(
                            "QUALITY.UNSAFE_HTML",
                            "Active HTML or unsafe attributes are not allowed in card fields",
                        )
                        .with_row(row),
                    );
                }
            }
        }
    }

    let expected_retrievals = check_batch_structural_and_card_criticals(
        req.qa_csv,
        req.cloze_csv,
        &review,
        &notes_diagnostics,
        &mut diagnostics,
    );

    let retrieval_count = review.total_cards;
    if retrieval_count == 0 {
        diagnostics.push(diag_warn(
            "QUALITY.EMPTY_BATCH",
            "Batch contains zero retrievals (empty or headers-only CSV inputs)",
        ));
    }

    // Fail-closed: `quick` só faz checagens estruturais/HTML e NÃO avalia reviews.
    // Aceitar `mode=quick` em uma chamada de avaliação devolvia PASS com
    // `reviewed_count = 0` — um passe livre silencioso sobre lote sem revisão
    // editorial. O lote vira FAIL apontando explicitamente o que ficou de fora.
    if evaluate_reviews && req.mode == QualityMode::Quick {
        diagnostics.push(diag_critical(
            "QUALITY.QUICK_SKIPS_REVIEWS",
            "mode='quick' does not validate editorial reviews (reviewed_count is always 0): it cannot certify evaluated reviews or export readiness. Re-run evaluate_quality with mode='strict' to validate the QualityReview list against this snapshot_hash.",
        ));
    }

    let (obligation_count, covered_obligation_count, reviewed_count) = match req.mode {
        QualityMode::Quick => (0, 0, 0),
        QualityMode::Strict => {
            // Uma única passada de `review_batch_information` (calculada acima) é
            // reaproveitada aqui; antes o lote era reanalisado do zero.
            diagnostics.extend(crate::quality_content::review_content_with_review(
                req.qa_csv,
                req.cloze_csv,
                &review,
            ));

            let source_map = validate_sources(req.sources, &mut diagnostics);
            let obligation_map =
                validate_obligations(req.obligations, &source_map, &mut diagnostics);
            let covered_obligations = validate_bindings(
                req.bindings,
                &expected_retrievals,
                &source_map,
                &obligation_map,
                &card_field_text,
                &mut diagnostics,
            );

            let reviewed = if let Some(reviews) = req.reviews {
                validate_reviews(
                    reviews,
                    &expected_retrievals,
                    &snapshot_hash,
                    &mut diagnostics,
                )
            } else {
                diagnostics.push(diag_warn(
                    "QUALITY.REVIEWS_REQUIRED",
                    "prepare_quality ignores review state; run evaluate_quality with current per-retrieval reviews",
                ));
                0
            };
            (req.obligations.len(), covered_obligations.len(), reviewed)
        }
    };

    let verdict = if diagnostics.iter().any(|d| d.severity == Severity::Critical) {
        "FAIL"
    } else if diagnostics.iter().any(|d| d.severity == Severity::Warn) {
        "INCOMPLETE"
    } else {
        "PASS"
    };

    QualityReport {
        schema_version: QUALITY_SCHEMA_VERSION.to_owned(),
        mode: mode.to_owned(),
        snapshot_hash,
        content_hash: content_hash.clone(),
        // `receipt_hash` é o mesmo digest de `content_hash`, exposto sob o nome
        // aceito por `export_reviewed_files.receipt_hash`.
        receipt_hash: content_hash,
        verdict: verdict.to_owned(),
        clinical_correctness_certified: false,
        export_authorized: false,
        retrieval_count,
        reviewed_count,
        obligation_count,
        covered_obligation_count,
        diagnostics,
        notes_diagnostics,
        guidance: build_guidance(mode, req.mode),
        review,
    }
}

/// Validate batch integrity, source/obligation/binding graph, and compute the
/// review-independent `snapshot_hash` using `QualityPrepareInput` without reviews.
#[must_use]
pub fn prepare_quality_input(input: &QualityPrepareInput) -> QualityReport {
    let req = QualityRequestRef {
        qa_csv: &input.qa_csv,
        cloze_csv: &input.cloze_csv,
        mode: input.mode,
        sources: &input.sources,
        obligations: &input.obligations,
        bindings: &input.bindings,
        reviews: None,
    };
    run_quality(&req)
}

/// Validate batch integrity, source/obligation/binding graph, and compute the
/// review-independent `snapshot_hash` while ignoring `input.reviews`.
#[must_use]
pub fn prepare_quality(input: &QualityInput) -> QualityReport {
    let req = QualityRequestRef {
        qa_csv: &input.qa_csv,
        cloze_csv: &input.cloze_csv,
        mode: input.mode,
        sources: &input.sources,
        obligations: &input.obligations,
        bindings: &input.bindings,
        reviews: None,
    };
    run_quality(&req)
}

/// Validate batch integrity, source/obligation/binding graph, and current
/// per-retrieval editorial reviews against the computed `snapshot_hash`.
#[must_use]
pub fn evaluate_quality(input: &QualityInput) -> QualityReport {
    let req = QualityRequestRef {
        qa_csv: &input.qa_csv,
        cloze_csv: &input.cloze_csv,
        mode: input.mode,
        sources: &input.sources,
        obligations: &input.obligations,
        bindings: &input.bindings,
        reviews: Some(&input.reviews),
    };
    run_quality(&req)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unclosed_cloze_marker_uses_byte_offsets_not_char_indices() {
        // Regressão: índices de `char` comparados com offsets de byte marcavam como
        // malformada qualquer sentença acentuada que precedesse o marcador.
        assert!(!has_unclosed_cloze_marker(
            "O tratamento é {{c1::aspirina}} na fase aguda."
        ));
        assert!(!has_unclosed_cloze_marker(
            "AÇÕES: {{c1::dupla antiagregação}} reduz eventos."
        ));
        assert!(!has_unclosed_cloze_marker("ação {{c1::x}} ação {{c2::y}}"));
        // Marcadores realmente não fechados continuam detectados.
        assert!(has_unclosed_cloze_marker("O tratamento é {{c1::aspirina"));
        assert!(has_unclosed_cloze_marker("ção {{c1"));
        assert!(!has_unclosed_cloze_marker(
            "marcador bem formado {{c12::x}}"
        ));
    }

    #[test]
    fn prepare_quality_input_matches_prepare_quality_snapshot() {
        let prep_input = QualityPrepareInput {
            qa_csv: "Enunciado|Resposta\nPergunta?|Resposta.\n".to_owned(),
            cloze_csv: "Sentença|Notas Adicionais\n{{c1::Item}} teste|Nota.\n".to_owned(),
            mode: QualityMode::Strict,
            sources: vec![QualitySource {
                id: "S1".to_owned(),
                title: "T".to_owned(),
                version: "1.0".to_owned(),
                locator: "p1".to_owned(),
                text: "Pergunta? Resposta. Item teste".to_owned(),
            }],
            obligations: vec![QualityObligation {
                id: "O1".to_owned(),
                description: "Obl".to_owned(),
                source_ids: vec!["S1".to_owned()],
            }],
            bindings: vec![],
        };

        let legacy_input = QualityInput {
            qa_csv: prep_input.qa_csv.clone(),
            cloze_csv: prep_input.cloze_csv.clone(),
            mode: QualityMode::Strict,
            sources: prep_input.sources.clone(),
            obligations: prep_input.obligations.clone(),
            bindings: prep_input.bindings.clone(),
            reviews: vec![],
        };

        let rep1 = prepare_quality_input(&prep_input);
        let rep2 = prepare_quality(&legacy_input);
        assert_eq!(rep1.snapshot_hash, rep2.snapshot_hash);
        assert_eq!(rep1.mode, "prepare");
        assert_eq!(rep1.verdict, rep2.verdict);
    }

    #[test]
    fn quality_prepare_input_rejects_unknown_reviews_field() {
        let json_with_reviews = serde_json::json!({
            "qa_csv": "",
            "cloze_csv": "",
            "reviews": []
        });
        let result = serde_json::from_value::<QualityPrepareInput>(json_with_reviews);
        assert!(
            result.is_err(),
            "QualityPrepareInput must deny unknown fields (reviews)"
        );
    }

    #[test]
    fn quality_mode_defaults_to_strict() {
        assert_eq!(QualityMode::default(), QualityMode::Strict);

        let json = serde_json::json!({
            "qa_csv": "Enunciado|Resposta\nP?|R.\n",
            "cloze_csv": "Sentença|Notas Adicionais\n{{c1::A}}|N\n"
        });
        let prep: QualityPrepareInput = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(prep.mode, QualityMode::Strict);

        let input: QualityInput = serde_json::from_value(json).unwrap();
        assert_eq!(input.mode, QualityMode::Strict);
    }

    #[test]
    fn quality_mode_deserializes_variants_case_tolerantly() {
        let json_quick = serde_json::json!({
            "qa_csv": "",
            "cloze_csv": "",
            "mode": "quick"
        });
        let prep: QualityPrepareInput = serde_json::from_value(json_quick).unwrap();
        assert_eq!(prep.mode, QualityMode::Quick);

        let json_quick_pascal = serde_json::json!({
            "qa_csv": "",
            "cloze_csv": "",
            "mode": "Quick"
        });
        let prep2: QualityPrepareInput = serde_json::from_value(json_quick_pascal).unwrap();
        assert_eq!(prep2.mode, QualityMode::Quick);

        let json_strict = serde_json::json!({
            "qa_csv": "",
            "cloze_csv": "",
            "mode": "strict"
        });
        let prep3: QualityPrepareInput = serde_json::from_value(json_strict).unwrap();
        assert_eq!(prep3.mode, QualityMode::Strict);
    }

    #[test]
    fn quick_mode_structural_only_passes_without_graph() {
        let input = QualityPrepareInput {
            qa_csv: "Enunciado|Resposta|Campo de Estudo|Notas Adicionais|Imagens Relacionadas|Referências|Etiquetas\nQual o manejo inicial recomendado no protocolo Alfa?|Administrar conduta de primeira linha.|Neurologia|Nota complementar com contexto suficiente para revisao.||Diretriz 2026|neurologia::alfa\n".to_owned(),
            cloze_csv: "Sentença|Notas Adicionais|Campo de Estudo|Imagens Relacionadas|Referências|Etiquetas\nNo manejo do protocolo Alfa, indica-se {{c1::Plasmaferese::terapia}} na fase aguda.|Nota complementar com contexto suficiente para revisao.|Neurologia||Diretriz 2026|neurologia::alfa\n".to_owned(),
            mode: QualityMode::Quick,
            sources: vec![],
            obligations: vec![],
            bindings: vec![],
        };
        let rep = prepare_quality_input(&input);
        assert_eq!(rep.verdict, "PASS", "diagnostics: {:?}", rep.diagnostics);
        assert!(!rep.clinical_correctness_certified);
        assert!(!rep.export_authorized);
        assert_eq!(rep.obligation_count, 0);
        assert_eq!(rep.covered_obligation_count, 0);
        assert_eq!(rep.reviewed_count, 0);
        assert!(
            !rep.diagnostics
                .iter()
                .any(|d| d.code.as_str() == "QUALITY.REVIEWS_REQUIRED")
        );
        assert!(
            !rep.diagnostics
                .iter()
                .any(|d| d.code.as_str() == "QUALITY.NO_OBLIGATIONS")
        );
    }

    #[test]
    fn strict_mode_requires_reviews_and_sources() {
        let input = QualityPrepareInput {
            qa_csv: "Enunciado|Resposta|Campo de Estudo|Notas Adicionais|Imagens Relacionadas|Referências|Etiquetas\nQual o manejo inicial recomendado no protocolo Alfa?|Administrar conduta de primeira linha.|Neurologia|Nota complementar com contexto suficiente para revisao.||Diretriz 2026|neurologia::alfa\n".to_owned(),
            cloze_csv: "Sentença|Notas Adicionais|Campo de Estudo|Imagens Relacionadas|Referências|Etiquetas\nNo manejo do protocolo Alfa, indica-se {{c1::Plasmaferese::terapia}} na fase aguda.|Nota complementar com contexto suficiente para revisao.|Neurologia||Diretriz 2026|neurologia::alfa\n".to_owned(),
            mode: QualityMode::Strict,
            sources: vec![],
            obligations: vec![],
            bindings: vec![],
        };
        let rep = prepare_quality_input(&input);
        assert_eq!(rep.verdict, "INCOMPLETE");
        assert!(
            rep.diagnostics
                .iter()
                .any(|d| d.code.as_str() == "QUALITY.REVIEWS_REQUIRED")
        );
        assert!(
            rep.diagnostics
                .iter()
                .any(|d| d.code.as_str() == "QUALITY.NO_OBLIGATIONS")
        );
    }

    #[test]
    fn quick_mode_catches_unsafe_html() {
        let input = QualityPrepareInput {
            qa_csv: "Enunciado|Resposta|Campo de Estudo|Notas Adicionais|Imagens Relacionadas|Referências|Etiquetas\n<script>alert(1)</script>|Resposta.|Cardiologia||||\n".to_owned(),
            cloze_csv: "Sentença|Notas Adicionais|Campo de Estudo|Imagens Relacionadas|Referências|Etiquetas\n{{c1::Item}} teste|Nota.|Cardiologia|||\n".to_owned(),
            mode: QualityMode::Quick,
            sources: vec![],
            obligations: vec![],
            bindings: vec![],
        };
        let rep = prepare_quality_input(&input);
        assert_eq!(rep.verdict, "FAIL");
        assert!(
            rep.diagnostics
                .iter()
                .any(|d| d.code.as_str() == "QUALITY.UNSAFE_HTML")
        );
    }

    #[test]
    fn quick_mode_catches_structural_card_criticals() {
        let input = QualityPrepareInput {
            qa_csv: "Enunciado|Resposta|Campo de Estudo|Notas Adicionais|Imagens Relacionadas|Referências|Etiquetas\n|Resposta.|Cardiologia||||\n".to_owned(),
            cloze_csv: "Sentença|Notas Adicionais|Campo de Estudo|Imagens Relacionadas|Referências|Etiquetas\n{{c1::Item}} teste|Nota.|Cardiologia|||\n".to_owned(),
            mode: QualityMode::Quick,
            sources: vec![],
            obligations: vec![],
            bindings: vec![],
        };
        let rep = prepare_quality_input(&input);
        assert_eq!(rep.verdict, "FAIL");
        assert!(
            rep.diagnostics
                .iter()
                .any(|d| d.code.as_str() == "QUALITY.MALFORMED_QA")
        );
    }

    #[test]
    fn canonical_snapshot_invariant_to_all_permutations() {
        let src1 = QualitySource {
            id: "S1".to_owned(),
            title: "Fonte 1".to_owned(),
            version: "v1".to_owned(),
            locator: "loc1".to_owned(),
            text: "Texto fonte 1".to_owned(),
        };
        let src2 = QualitySource {
            id: "S2".to_owned(),
            title: "Fonte 2".to_owned(),
            version: "v2".to_owned(),
            locator: "loc2".to_owned(),
            text: "Texto fonte 2".to_owned(),
        };

        let obl1 = QualityObligation {
            id: "O1".to_owned(),
            description: "Oblig 1".to_owned(),
            source_ids: vec!["S2".to_owned(), "S1".to_owned()],
        };
        let obl2 = QualityObligation {
            id: "O2".to_owned(),
            description: "Oblig 2".to_owned(),
            source_ids: vec!["S1".to_owned()],
        };

        let ev1 = QualityEvidence {
            source_id: "S1".to_owned(),
            quote: "Texto".to_owned(),
            locator: "p.1".to_owned(),
            scope: "retrieval".to_owned(),
        };
        let ev2 = QualityEvidence {
            source_id: "S2".to_owned(),
            quote: "fonte 2".to_owned(),
            locator: "p.2".to_owned(),
            scope: "retrieval".to_owned(),
        };

        let binding1 = QualityBinding {
            note_type: "QA".to_owned(),
            source_row: 2,
            cloze_index: None,
            obligation_ids: vec!["O2".to_owned(), "O1".to_owned()],
            evidence: vec![ev2.clone(), ev1.clone()],
        };
        let binding2 = QualityBinding {
            note_type: "CL".to_owned(),
            source_row: 2,
            cloze_index: Some(1),
            obligation_ids: vec!["O1".to_owned()],
            evidence: vec![ev1.clone()],
        };

        // Permuted version of inputs
        let mut obl1_sorted_sources = obl1.clone();
        obl1_sorted_sources.source_ids = vec!["S1".to_owned(), "S2".to_owned()];

        let mut binding1_sorted = binding1.clone();
        binding1_sorted.obligation_ids = vec!["O1".to_owned(), "O2".to_owned()];
        binding1_sorted.evidence = vec![ev1.clone(), ev2.clone()];

        let input_orig = QualityPrepareInput {
            qa_csv: "Enunciado|Resposta\nP?|R.\n".to_owned(),
            cloze_csv: "Sentença|Notas Adicionais\n{{c1::A}}|N\n".to_owned(),
            mode: QualityMode::Strict,
            sources: vec![src1.clone(), src2.clone()],
            obligations: vec![obl1.clone(), obl2.clone()],
            bindings: vec![binding1.clone(), binding2.clone()],
        };

        let input_permuted = QualityPrepareInput {
            qa_csv: "Enunciado|Resposta\nP?|R.\n".to_owned(),
            cloze_csv: "Sentença|Notas Adicionais\n{{c1::A}}|N\n".to_owned(),
            mode: QualityMode::Strict,
            sources: vec![src2.clone(), src1.clone()],
            obligations: vec![obl2.clone(), obl1_sorted_sources],
            bindings: vec![binding2.clone(), binding1_sorted],
        };

        let rep_orig = prepare_quality_input(&input_orig);
        let rep_perm = prepare_quality_input(&input_permuted);

        assert_eq!(rep_orig.snapshot_hash, rep_perm.snapshot_hash);
    }

    #[test]
    fn canonical_snapshot_preserves_multiplicity() {
        let src1 = QualitySource {
            id: "S1".to_owned(),
            title: "Fonte 1".to_owned(),
            version: "v1".to_owned(),
            locator: "loc1".to_owned(),
            text: "Texto".to_owned(),
        };

        let input_single = QualityPrepareInput {
            qa_csv: "Enunciado|Resposta\nP?|R.\n".to_owned(),
            cloze_csv: "".to_owned(),
            mode: QualityMode::Strict,
            sources: vec![src1.clone()],
            obligations: vec![],
            bindings: vec![],
        };

        let input_duplicate = QualityPrepareInput {
            qa_csv: "Enunciado|Resposta\nP?|R.\n".to_owned(),
            cloze_csv: "".to_owned(),
            mode: QualityMode::Strict,
            sources: vec![src1.clone(), src1.clone()],
            obligations: vec![],
            bindings: vec![],
        };

        let rep_single = prepare_quality_input(&input_single);
        let rep_dup = prepare_quality_input(&input_duplicate);

        assert_ne!(
            rep_single.snapshot_hash, rep_dup.snapshot_hash,
            "Multiplicity distinction must be preserved in snapshot hash"
        );
    }

    #[test]
    fn quality_report_json_schema() {
        let schema = schemars::schema_for!(QualityReport);
        let val = serde_json::to_value(&schema).unwrap();
        assert!(val.is_object());
        assert!(
            val["properties"]["notes_diagnostics"].is_object(),
            "notes_diagnostics deve entrar no schema do relatório"
        );
        assert!(
            val["$defs"]["Diagnostic"]["properties"]["cause_code"].is_object(),
            "cause_code deve entrar no schema de Diagnostic"
        );
    }

    #[test]
    fn quote_occurs_in_field_accepts_raw_html_visible_text_and_blank() {
        // Positivo: match literal no HTML cru.
        assert!(quote_occurs_in_field(
            "<b>Marcador Alfa</b> prevalece.",
            "<b>Marcador Alfa</b>"
        ));
        // Positivo: só o texto visível casa (quote atravessa a tag).
        assert!(quote_occurs_in_field(
            "<b>Marcador Alfa</b> prevalece.",
            "Marcador Alfa prevalece"
        ));
        // Positivo: CRLF no quote contra LF no campo.
        assert!(quote_occurs_in_field(
            "Linha um\nLinha dois",
            "Linha um\r\nLinha dois"
        ));
        // Positivo: entidades decodificadas no texto visível.
        assert!(quote_occurs_in_field("Alfa &amp; Beta", "Alfa & Beta"));
        // Negativo: quote ausente do campo.
        assert!(!quote_occurs_in_field(
            "Explicação clínica sintética.",
            "Marcador Alfa"
        ));
        // Negativo: campo vazio.
        assert!(!quote_occurs_in_field("", "Marcador Alfa"));
        // Negativo: quote em branco nunca é evidência válida do campo.
        assert!(!quote_occurs_in_field("Marcador Alfa", "   "));
        assert!(!quote_occurs_in_field("Marcador Alfa", ""));
    }
}
