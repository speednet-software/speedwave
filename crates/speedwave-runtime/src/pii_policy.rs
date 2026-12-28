use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const PII_RULE_NAME_MAX_LEN: usize = 64;
const PII_PATTERN_MIN_LEN: usize = 3;
const PII_PATTERN_MAX_QUANTIFIER: u32 = 128;
const KNOWN_VALIDATORS: [&str; 4] = ["pesel", "nip", "iban", "luhn"];

fn default_true() -> bool {
    true
}

/// Per-rule-id enablement in a v3 `categories` map (template or user policy),
/// mirroring the engine's `CategoryFlags` as an independent serde type since
/// writer and reader schemas are validated separately.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RuleFlags {
    /// Whether hits in this rule are tokenized (sealed) before leaving the engine.
    pub tokenize: bool,
    /// Whether hits in this rule are logged (observation mode).
    pub log: bool,
}

fn or_rule_flags(a: RuleFlags, b: RuleFlags) -> RuleFlags {
    RuleFlags {
        tokenize: a.tokenize || b.tokenize,
        log: a.log || b.log,
    }
}

/// One literal keyword substitution (mirrors `pii-engine`'s `KeywordV3`):
/// an exact string and the alias substituted for it, bidirectionally, in the proxy.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeywordV3 {
    /// The literal text to mask; matched case-sensitively unless `case_sensitive` is `false`.
    pub r#match: String,
    /// The alias substituted for `match`; must match `^[A-Za-z][A-Za-z0-9]*$`.
    pub alias: String,
    /// Whether matching is case-sensitive; defaults to `true`.
    #[serde(default = "default_true")]
    pub case_sensitive: bool,
}

/// An additive detection rule defined by a template or user policy: full schema
/// (id/patterns/validator) plus its own `{tokenize, log}` pair, distinct from a
/// library rule (which carries no flags — the library defines detection, not policy).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnRuleV3 {
    /// Rule id, `^[A-Z][A-Z0-9_]{0,63}$`; must not collide with a library rule id.
    pub id: String,
    /// Human-readable name shown in UI and audit.
    pub display_name: String,
    /// Regex patterns; a hit on any one counts as a hit on the rule.
    pub patterns: Vec<String>,
    /// Named checksum validator (`pesel`/`nip`/`iban`/`luhn`), run on a match before it counts as a hit.
    #[serde(default)]
    pub validator: Option<String>,
    /// Whether patterns are matched case-sensitively; defaults to `true`.
    #[serde(default = "default_true")]
    pub case_sensitive: bool,
    /// Whether hits in this rule are tokenized (sealed) before leaving the engine.
    pub tokenize: bool,
    /// Whether hits in this rule are logged (observation mode).
    pub log: bool,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LibraryRule {
    pub id: String,
    pub display_name: String,
    pub patterns: Vec<String>,
    #[serde(default)]
    pub validator: Option<String>,
}

#[derive(Deserialize)]
struct LibraryFile {
    version: u32,
    rules: Vec<LibraryRule>,
}

static RULE_ID_RE: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"^[A-Z][A-Z0-9_]{0,63}$"));
static KEYWORD_ALIAS_RE: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9]*$"));
static TEMPLATE_ID_RE: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9-]{1,63}$"));

fn id_regex(re: &'static LazyLock<Result<Regex, regex::Error>>) -> Result<&'static Regex, String> {
    (**re)
        .as_ref()
        .map_err(|e| format!("internal id pattern failed to compile: {e}"))
}

fn validate_rule_id(id: &str) -> Result<(), String> {
    if !id_regex(&RULE_ID_RE)?.is_match(id) {
        return Err(format!(
            "rule id \"{id}\" must match ^[A-Z][A-Z0-9_]{{0,63}}$"
        ));
    }
    Ok(())
}

fn load_rule_library() -> anyhow::Result<Vec<LibraryRule>> {
    const RAW: &str = include_str!("../../../mcp-servers/policies/rules.yaml");
    let file: LibraryFile = serde_yaml_ng::from_str(RAW)
        .map_err(|e| anyhow::anyhow!("built-in rule library failed to parse: {e}"))?;
    if file.version != 3 {
        anyhow::bail!(
            "built-in rule library has unsupported version {}, expected 3",
            file.version
        );
    }
    let mut seen = HashSet::new();
    for r in &file.rules {
        validate_rule_id(&r.id).map_err(|e| anyhow::anyhow!("built-in rule library: {e}"))?;
        if !seen.insert(r.id.clone()) {
            anyhow::bail!("built-in rule library has duplicate rule id \"{}\"", r.id);
        }
        if r.patterns.is_empty() {
            anyhow::bail!("built-in rule library rule \"{}\" has no patterns", r.id);
        }
    }
    Ok(file.rules)
}

static RULE_LIBRARY: LazyLock<anyhow::Result<Vec<LibraryRule>>> = LazyLock::new(load_rule_library);

/// The built-in rule library, parsed once from the embedded `rules.yaml`.
pub fn rule_library() -> anyhow::Result<&'static [LibraryRule]> {
    match &*RULE_LIBRARY {
        Ok(v) => Ok(v),
        Err(e) => Err(anyhow::anyhow!("{e}")),
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyTemplate {
    version: u32,
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub categories: HashMap<String, RuleFlags>,
    #[serde(default)]
    pub rules: Vec<OwnRuleV3>,
    #[serde(default)]
    keywords: Vec<KeywordV3>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolvedPiiPolicySource {
    pub policies: Vec<String>,
    pub forced: Vec<String>,
}

/// One rule as written to `policy.json` v3: library or additive-rule fields
/// plus the flags resolved for it in the effective policy set.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RuleOutput {
    /// Rule id.
    pub id: String,
    /// Human-readable name shown in UI and audit.
    pub display_name: String,
    /// Regex patterns; a hit on any one counts as a hit.
    pub patterns: Vec<String>,
    /// Named checksum validator, when the rule declares one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validator: Option<String>,
    /// Whether patterns are matched case-sensitively.
    pub case_sensitive: bool,
    /// Whether hits are tokenized (sealed) before leaving the engine.
    pub tokenize: bool,
    /// Whether hits are logged (observation mode).
    pub log: bool,
}

/// The fully-resolved policy written to `policy.json` v3, consumed by
/// `speedwave_pii_engine::compile_policy_v3`. Self-contained: every rule and
/// keyword is rendered inline, no reference back to a library or template.
/// `Default` is the compiled-in fallback: every library rule tokenized, no
/// additive rules or keywords.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedPiiPolicy {
    /// Schema version; the engine supports exactly 3.
    pub version: u32,
    /// Provenance of this resolved policy.
    pub source: ResolvedPiiPolicySource,
    /// Rules with at least one flag on, library rules (file order) then additive
    /// rules (id order).
    pub rules: Vec<RuleOutput>,
    /// Literal keyword substitutions, union of the effective policy set.
    pub keywords: Vec<KeywordV3>,
}

impl Default for ResolvedPiiPolicy {
    fn default() -> Self {
        safe_default_policy()
    }
}

fn safe_default_policy() -> ResolvedPiiPolicy {
    let rules = rule_library()
        .map(|lib| {
            lib.iter()
                .map(|r| RuleOutput {
                    id: r.id.clone(),
                    display_name: r.display_name.clone(),
                    patterns: r.patterns.clone(),
                    validator: r.validator.clone(),
                    case_sensitive: true,
                    tokenize: true,
                    log: false,
                })
                .collect()
        })
        .unwrap_or_default();
    ResolvedPiiPolicy {
        version: 3,
        source: ResolvedPiiPolicySource::default(),
        rules,
        keywords: Vec::new(),
    }
}

/// Resolves the detector switch: the user opt-in.
pub fn resolve_pii_ner(user: Option<&crate::config::PiiPolicyUserConfig>) -> bool {
    user.and_then(|u| u.pii_ner_enabled).unwrap_or(false)
}

/// Whether the hub filters this project's tool results for PII.
pub fn pii_protection_active(user: Option<&crate::config::PiiPolicyUserConfig>) -> bool {
    resolve_pii_ner(user)
        || resolve_pii_policy(user, false)
            .map_or(true, |p| !p.rules.is_empty() || !p.keywords.is_empty())
}

/// Whether the detector is on for a project.
pub fn pii_ner_enabled_for_project(project: &str) -> bool {
    pii_ner_enabled_for_project_in(crate::consts::data_dir(), project).unwrap_or(false)
}

/// Like `pii_ner_enabled_for_project`, for a data directory.
pub fn pii_ner_enabled_for_project_in(data_dir: &Path, project: &str) -> anyhow::Result<bool> {
    crate::settings::load_in(data_dir, project)
        .map(|loaded| resolve_pii_ner(loaded.settings.policy.as_ref()))
        .or_else(|e| match e {
            crate::settings::SettingsError::UnknownProject(_) => Ok(false),
            other => Err(other),
        })
        .map_err(Into::into)
}

fn validate_value_pattern(pattern: &str) -> Result<(), String> {
    if pattern.len() < PII_PATTERN_MIN_LEN || pattern.len() > crate::consts::PII_MAX_PATTERN_LENGTH
    {
        return Err(format!(
            "pattern length {} is outside the allowed {PII_PATTERN_MIN_LEN}..={} bytes",
            pattern.len(),
            crate::consts::PII_MAX_PATTERN_LENGTH
        ));
    }
    let compiled = Regex::new(pattern).map_err(|e| format!("pattern does not compile: {e}"))?;
    if compiled.is_match("") {
        return Err("pattern must not match the empty string".to_string());
    }
    scan_quantifier_bounds(pattern)?;
    scan_nested_quantifiers(pattern)
}

fn validate_own_rule(r: &OwnRuleV3, library_ids: &HashSet<&str>) -> Result<(), String> {
    validate_rule_id(&r.id)?;
    if library_ids.contains(r.id.as_str()) {
        return Err(format!(
            "rule id \"{}\" collides with a built-in library rule",
            r.id
        ));
    }
    if r.display_name.trim().is_empty() {
        return Err(format!("rule \"{}\": display name must not be empty", r.id));
    }
    if r.display_name.len() > PII_RULE_NAME_MAX_LEN {
        return Err(format!(
            "rule \"{}\": display name exceeds {PII_RULE_NAME_MAX_LEN} bytes",
            r.id
        ));
    }
    if r.patterns.is_empty() {
        return Err(format!("rule \"{}\": must have at least one pattern", r.id));
    }
    for p in &r.patterns {
        validate_value_pattern(p).map_err(|e| format!("rule \"{}\": {e}", r.id))?;
    }
    if let Some(v) = &r.validator {
        if !KNOWN_VALIDATORS.contains(&v.as_str()) {
            return Err(format!("rule \"{}\": unknown validator \"{v}\"", r.id));
        }
    }
    Ok(())
}

fn validate_keyword_fields(kw: &KeywordV3) -> Result<(), String> {
    let min = crate::consts::PII_KEYWORD_MIN_CHARS;
    let max = crate::consts::PII_KEYWORD_MAX_CHARS;
    let match_len = kw.r#match.chars().count();
    if !(min..=max).contains(&match_len) {
        return Err(format!(
            "keyword match \"{}\" must be {min}-{max} characters",
            kw.r#match
        ));
    }
    let alias_len = kw.alias.chars().count();
    if !(min..=max).contains(&alias_len) {
        return Err(format!(
            "keyword alias \"{}\" must be {min}-{max} characters",
            kw.alias
        ));
    }
    if !id_regex(&KEYWORD_ALIAS_RE)?.is_match(&kw.alias) {
        return Err(format!(
            "keyword alias \"{}\" must match ^[A-Za-z][A-Za-z0-9]*$",
            kw.alias
        ));
    }
    if kw.r#match.to_lowercase() == kw.alias.to_lowercase() {
        return Err(format!(
            "keyword match and alias must differ: \"{}\"",
            kw.r#match
        ));
    }
    Ok(())
}

fn merge_and_validate_keywords(raw: Vec<KeywordV3>) -> Result<Vec<KeywordV3>, String> {
    if raw.len() > crate::consts::PII_MAX_KEYWORDS {
        return Err(format!(
            "too many keywords: {} exceeds the limit of {}",
            raw.len(),
            crate::consts::PII_MAX_KEYWORDS
        ));
    }
    for kw in &raw {
        validate_keyword_fields(kw)?;
    }

    let mut merged: Vec<KeywordV3> = Vec::new();
    for kw in raw {
        match merged.iter().find(|m| m.r#match == kw.r#match) {
            None => merged.push(kw),
            Some(existing) => {
                if existing.alias != kw.alias || existing.case_sensitive != kw.case_sensitive {
                    return Err(format!(
                        "keyword \"{}\" is defined with a different alias or caseSensitive flag \
                         across policies in the effective set",
                        kw.r#match
                    ));
                }
            }
        }
    }

    let matches: HashSet<&str> = merged.iter().map(|k| k.r#match.as_str()).collect();
    let mut seen_alias = HashSet::new();
    for kw in &merged {
        if !seen_alias.insert(kw.alias.clone()) {
            return Err(format!(
                "duplicate keyword alias \"{}\" across policies in the effective set",
                kw.alias
            ));
        }
        if matches.contains(kw.alias.as_str()) {
            return Err(format!(
                "keyword alias \"{}\" collides with another keyword's match",
                kw.alias
            ));
        }
    }

    Ok(merged)
}

fn validate_template(t: &PolicyTemplate, library_ids: &HashSet<&str>) -> Result<(), String> {
    if t.version != 3 {
        return Err(format!("unsupported version {}, expected 3", t.version));
    }
    if t.id == "custom" {
        return Err("template id \"custom\" is reserved".to_string());
    }
    if !id_regex(&TEMPLATE_ID_RE)?.is_match(&t.id) {
        return Err(format!(
            "template id \"{}\" must match ^[a-z][a-z0-9-]{{1,63}}$",
            t.id
        ));
    }
    for rule_id in t.categories.keys() {
        if !library_ids.contains(rule_id.as_str()) {
            return Err(format!(
                "template \"{}\": categories references unknown rule id \"{rule_id}\"",
                t.id
            ));
        }
    }
    let mut seen = HashSet::new();
    for r in &t.rules {
        validate_own_rule(r, library_ids)?;
        if !seen.insert(r.id.clone()) {
            return Err(format!(
                "template \"{}\": duplicate rule id \"{}\"",
                t.id, r.id
            ));
        }
    }
    for kw in &t.keywords {
        validate_keyword_fields(kw).map_err(|e| format!("template \"{}\": {e}", t.id))?;
    }
    Ok(())
}

fn load_builtin_templates() -> anyhow::Result<Vec<PolicyTemplate>> {
    const RAW: [(&str, &str); 3] = [
        (
            "strict",
            include_str!("../../../mcp-servers/policies/templates/strict.yaml"),
        ),
        (
            "gdpr-art32",
            include_str!("../../../mcp-servers/policies/templates/gdpr-art32.yaml"),
        ),
        (
            "eu-ai-act-art5",
            include_str!("../../../mcp-servers/policies/templates/eu-ai-act-art5.yaml"),
        ),
    ];
    let library = rule_library()?;
    let library_ids: HashSet<&str> = library.iter().map(|r| r.id.as_str()).collect();

    let mut templates = Vec::with_capacity(RAW.len());
    for (expected_id, raw) in RAW {
        let template: PolicyTemplate = serde_yaml_ng::from_str(raw).map_err(|e| {
            anyhow::anyhow!("builtin PII template \"{expected_id}\" failed to parse: {e}")
        })?;
        if template.id != expected_id {
            anyhow::bail!(
                "builtin PII template file mismatch: expected id \"{expected_id}\", got \"{}\"",
                template.id
            );
        }
        validate_template(&template, &library_ids)
            .map_err(|e| anyhow::anyhow!("builtin PII template \"{expected_id}\" invalid: {e}"))?;
        templates.push(template);
    }
    Ok(templates)
}

static TEMPLATES: LazyLock<anyhow::Result<Vec<PolicyTemplate>>> =
    LazyLock::new(load_builtin_templates);

/// Every shipped PII policy template, parsed once from the embedded YAMLs.
pub fn builtin_templates() -> anyhow::Result<&'static [PolicyTemplate]> {
    match &*TEMPLATES {
        Ok(v) => Ok(v),
        Err(e) => Err(anyhow::anyhow!("{e}")),
    }
}

fn validate_policy_id_against_templates(
    id: &str,
    templates: &[PolicyTemplate],
) -> Result<(), String> {
    if !id_regex(&TEMPLATE_ID_RE)?.is_match(id) {
        return Err(format!(
            "policy id \"{id}\" must match ^[a-z][a-z0-9-]{{1,63}}$"
        ));
    }
    if templates.iter().any(|t| t.id == id) {
        return Err(format!(
            "policy id \"{id}\" collides with a built-in template id"
        ));
    }
    Ok(())
}

fn validate_policy_definition_contents(
    def: &crate::config::PiiPolicyDefinition,
    library_ids: &HashSet<&str>,
) -> Result<(), String> {
    if def.name.trim().is_empty() {
        return Err(format!("policy \"{}\": name must not be empty", def.id));
    }
    for rule_id in def.categories.keys() {
        if !library_ids.contains(rule_id.as_str()) {
            return Err(format!(
                "policy \"{}\": categories references unknown rule id \"{rule_id}\"",
                def.id
            ));
        }
    }
    if def.rules.len() > crate::consts::PII_MAX_RULES {
        return Err(format!(
            "policy \"{}\": at most {} rules are allowed",
            def.id,
            crate::consts::PII_MAX_RULES
        ));
    }
    let mut seen = HashSet::new();
    for r in &def.rules {
        validate_own_rule(r, library_ids).map_err(|e| format!("policy \"{}\": {e}", def.id))?;
        if !seen.insert(r.id.clone()) {
            return Err(format!(
                "policy \"{}\": duplicate rule id \"{}\"",
                def.id, r.id
            ));
        }
    }
    if def.keywords.len() > crate::consts::PII_MAX_KEYWORDS {
        return Err(format!(
            "policy \"{}\": at most {} keywords are allowed",
            def.id,
            crate::consts::PII_MAX_KEYWORDS
        ));
    }
    for kw in &def.keywords {
        validate_keyword_fields(kw).map_err(|e| format!("policy \"{}\": {e}", def.id))?;
    }
    Ok(())
}

/// Save-time gate for a full user PII policy selection: per-definition
/// validation, id collisions/duplicates, and unknown ids in `policies`.
pub fn validate_user_policy_config(cfg: &crate::config::PiiPolicyUserConfig) -> Result<(), String> {
    let templates = builtin_templates().map_err(|e| e.to_string())?;
    let library = rule_library().map_err(|e| e.to_string())?;
    let library_ids: HashSet<&str> = library.iter().map(|r| r.id.as_str()).collect();

    let mut seen_ids = HashSet::new();
    for def in &cfg.custom_policies {
        validate_policy_id_against_templates(&def.id, templates)?;
        if !seen_ids.insert(def.id.clone()) {
            return Err(format!("duplicate custom policy id \"{}\"", def.id));
        }
        validate_policy_definition_contents(def, &library_ids)?;
    }

    let known_ids: HashSet<&str> = templates
        .iter()
        .map(|t| t.id.as_str())
        .chain(cfg.custom_policies.iter().map(|d| d.id.as_str()))
        .collect();
    for id in &cfg.policies {
        if !known_ids.contains(id.as_str()) {
            return Err(format!("policy list references unknown id \"{id}\""));
        }
    }
    Ok(())
}

fn quantifier_at(b: &[u8], i: usize) -> Option<(usize, bool)> {
    match b.get(i) {
        Some(b'*') | Some(b'+') => {
            let mut len = 1;
            if b.get(i + 1) == Some(&b'?') {
                len += 1;
            }
            Some((len, true))
        }
        Some(b'{') => {
            if !matches!(b.get(i + 1), Some(c) if c.is_ascii_digit()) {
                return None;
            }
            let mut j = i + 1;
            while j < b.len() && b[j] != b'}' {
                j += 1;
            }
            if j >= b.len() {
                return None;
            }
            let body = std::str::from_utf8(&b[i + 1..j]).ok()?;
            let open_ended = body
                .split_once(',')
                .map(|(_, upper)| upper.is_empty())
                .unwrap_or(false);
            let mut len = j - i + 1;
            if b.get(j + 1) == Some(&b'?') {
                len += 1;
            }
            Some((len, open_ended))
        }
        _ => None,
    }
}

fn mark_unbounded(stack: &mut [bool]) {
    if let Some(last) = stack.last_mut() {
        *last = true;
    }
}

fn parse_counted_bounds(body: &str) -> Option<(u32, Option<u32>)> {
    match body.split_once(',') {
        None => {
            let n = body.parse().ok()?;
            Some((n, Some(n)))
        }
        Some((lower, "")) => Some((lower.parse().ok()?, None)),
        Some((lower, upper)) => Some((lower.parse().ok()?, Some(upper.parse().ok()?))),
    }
}

fn counted_quantifier_at(b: &[u8], i: usize) -> Option<(&str, usize)> {
    if b.get(i) != Some(&b'{') || !matches!(b.get(i + 1), Some(c) if c.is_ascii_digit()) {
        return None;
    }
    let mut j = i + 1;
    while j < b.len() && b[j] != b'}' {
        j += 1;
    }
    if j >= b.len() {
        return None;
    }
    let body = std::str::from_utf8(&b[i + 1..j]).ok()?;
    Some((body, j + 1 - i))
}

fn scan_quantifier_bounds(pattern: &str) -> Result<(), String> {
    let b = pattern.as_bytes();
    let mut i = 0usize;

    while i < b.len() {
        match b[i] {
            b'\\' => {
                i += if i + 1 < b.len() { 2 } else { 1 };
            }
            b'[' => {
                i += 1;
                if b.get(i) == Some(&b'^') {
                    i += 1;
                }
                if b.get(i) == Some(&b']') {
                    i += 1;
                }
                while i < b.len() && b[i] != b']' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b')' => {
                i += 1;
                if let Some((body, qlen)) = counted_quantifier_at(b, i) {
                    if let Some((lower, upper)) = parse_counted_bounds(body) {
                        if lower > PII_PATTERN_MAX_QUANTIFIER
                            || upper.is_some_and(|u| u > PII_PATTERN_MAX_QUANTIFIER)
                        {
                            return Err(format!(
                                "group quantifier \"{{{body}}}\" in pattern \"{pattern}\" exceeds the maximum of {PII_PATTERN_MAX_QUANTIFIER} repetitions"
                            ));
                        }
                    }
                    i += qlen;
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    Ok(())
}

fn scan_nested_quantifiers(pattern: &str) -> Result<(), String> {
    let b = pattern.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<bool> = Vec::new();

    while i < b.len() {
        match b[i] {
            b'\\' => {
                i += if i + 1 < b.len() { 2 } else { 1 };
                if let Some((qlen, open_ended)) = quantifier_at(b, i) {
                    if open_ended {
                        mark_unbounded(&mut stack);
                    }
                    i += qlen;
                }
            }
            b'[' => {
                i += 1;
                if b.get(i) == Some(&b'^') {
                    i += 1;
                }
                if b.get(i) == Some(&b']') {
                    i += 1;
                }
                while i < b.len() && b[i] != b']' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                if let Some((qlen, open_ended)) = quantifier_at(b, i) {
                    if open_ended {
                        mark_unbounded(&mut stack);
                    }
                    i += qlen;
                }
            }
            b'(' => {
                i += 1;
                if b.get(i) == Some(&b'?') {
                    i += 1;
                    if b.get(i) == Some(&b':') {
                        i += 1;
                    } else if b.get(i) == Some(&b'P') && b.get(i + 1) == Some(&b'<') {
                        i += 2;
                        while i < b.len() && b[i] != b'>' {
                            i += 1;
                        }
                        i += 1;
                    }
                }
                stack.push(false);
            }
            b')' => {
                let frame_unbounded = stack.pop().unwrap_or(false);
                i += 1;
                let trailing = quantifier_at(b, i);
                let trailing_open = trailing.map(|(_, oe)| oe).unwrap_or(false);
                if trailing_open && frame_unbounded {
                    return Err(
                        "nests an open-ended repeat inside another open-ended repeat".to_string(),
                    );
                }
                if let Some((qlen, _)) = trailing {
                    i += qlen;
                }
                if frame_unbounded || trailing_open {
                    mark_unbounded(&mut stack);
                }
            }
            _ => {
                i += 1;
                if let Some((qlen, open_ended)) = quantifier_at(b, i) {
                    if open_ended {
                        mark_unbounded(&mut stack);
                    }
                    i += qlen;
                }
            }
        }
    }
    Ok(())
}

struct PolicyMember<'a> {
    id: &'a str,
    categories: &'a HashMap<String, RuleFlags>,
    rules: &'a [OwnRuleV3],
    keywords: &'a [KeywordV3],
}

/// Resolves the selected policies into a policy.json v3 document.
pub fn resolve_pii_policy(
    user: Option<&crate::config::PiiPolicyUserConfig>,
    policies_locked: bool,
) -> Result<ResolvedPiiPolicy, String> {
    let templates = builtin_templates().map_err(|e| e.to_string())?;
    let library = rule_library().map_err(|e| e.to_string())?;
    let library_ids: HashSet<&str> = library.iter().map(|r| r.id.as_str()).collect();
    let custom_policies: &[crate::config::PiiPolicyDefinition] =
        user.map(|u| u.custom_policies.as_slice()).unwrap_or(&[]);

    let mut effective: Vec<String> = Vec::new();
    for id in user.map(|u| u.policies.as_slice()).unwrap_or(&[]) {
        if !effective.contains(id) {
            effective.push(id.clone());
        }
    }
    let forced = if policies_locked {
        effective.clone()
    } else {
        Vec::new()
    };

    if effective.is_empty() {
        return Ok(empty_policy());
    }

    let mut seen_custom_ids = HashSet::new();
    for def in custom_policies {
        if templates.iter().any(|t| t.id == def.id) {
            return Err(format!(
                "custom policy id \"{}\" collides with a built-in template id",
                def.id
            ));
        }
        if !seen_custom_ids.insert(def.id.as_str()) {
            return Err(format!("duplicate custom policy id \"{}\"", def.id));
        }
    }

    let mut members: Vec<PolicyMember> = Vec::with_capacity(effective.len());
    for id in &effective {
        if let Some(t) = templates.iter().find(|t| &t.id == id) {
            members.push(PolicyMember {
                id: &t.id,
                categories: &t.categories,
                rules: &t.rules,
                keywords: &t.keywords,
            });
        } else if let Some(d) = custom_policies.iter().find(|d| &d.id == id) {
            members.push(PolicyMember {
                id: &d.id,
                categories: &d.categories,
                rules: &d.rules,
                keywords: &d.keywords,
            });
        } else {
            return Err(format!("unknown PII policy id \"{id}\""));
        }
    }

    let mut merged_categories: HashMap<String, RuleFlags> = HashMap::new();
    for m in &members {
        for (rule_id, flags) in m.categories {
            if !library_ids.contains(rule_id.as_str()) {
                return Err(format!(
                    "policy \"{}\": categories references unknown rule id \"{rule_id}\"",
                    m.id
                ));
            }
            merged_categories
                .entry(rule_id.clone())
                .and_modify(|f| *f = or_rule_flags(*f, *flags))
                .or_insert(*flags);
        }
    }

    let mut own_rule_order: Vec<String> = Vec::new();
    let mut own_rules: HashMap<String, OwnRuleV3> = HashMap::new();
    for m in &members {
        for r in m.rules {
            validate_own_rule(r, &library_ids).map_err(|e| format!("policy \"{}\": {e}", m.id))?;
            match own_rules.get_mut(&r.id) {
                None => {
                    own_rule_order.push(r.id.clone());
                    own_rules.insert(r.id.clone(), r.clone());
                }
                Some(existing) => {
                    if existing.patterns != r.patterns
                        || existing.validator != r.validator
                        || existing.case_sensitive != r.case_sensitive
                    {
                        return Err(format!(
                            "rule id \"{}\" is defined with a different pattern set, validator, \
                             or caseSensitive flag across policies in the effective set",
                            r.id
                        ));
                    }
                    existing.tokenize = existing.tokenize || r.tokenize;
                    existing.log = existing.log || r.log;
                }
            }
        }
    }
    own_rule_order.sort();

    let mut raw_keywords: Vec<KeywordV3> = Vec::new();
    for m in &members {
        raw_keywords.extend(m.keywords.iter().cloned());
    }
    let keywords = merge_and_validate_keywords(raw_keywords)?;

    let mut rules: Vec<RuleOutput> = Vec::new();
    for lib in library {
        let flags = merged_categories
            .get(&lib.id)
            .copied()
            .unwrap_or(RuleFlags {
                tokenize: false,
                log: false,
            });
        if flags.tokenize || flags.log {
            rules.push(RuleOutput {
                id: lib.id.clone(),
                display_name: lib.display_name.clone(),
                patterns: lib.patterns.clone(),
                validator: lib.validator.clone(),
                case_sensitive: true,
                tokenize: flags.tokenize,
                log: flags.log,
            });
        }
    }
    for id in &own_rule_order {
        let r = &own_rules[id];
        if r.tokenize || r.log {
            rules.push(RuleOutput {
                id: r.id.clone(),
                display_name: r.display_name.clone(),
                patterns: r.patterns.clone(),
                validator: r.validator.clone(),
                case_sensitive: r.case_sensitive,
                tokenize: r.tokenize,
                log: r.log,
            });
        }
    }

    if rules.len() > crate::consts::PII_MAX_RULES {
        return Err(format!(
            "too many rules in the effective policy set: {} exceeds the limit of {}",
            rules.len(),
            crate::consts::PII_MAX_RULES
        ));
    }
    let total_patterns: usize = rules.iter().map(|r| r.patterns.len()).sum();
    if total_patterns > crate::consts::PII_MAX_PATTERNS {
        return Err(format!(
            "too many patterns in the effective policy set: {total_patterns} exceeds the limit of {}",
            crate::consts::PII_MAX_PATTERNS
        ));
    }

    Ok(ResolvedPiiPolicy {
        version: 3,
        source: ResolvedPiiPolicySource {
            policies: effective,
            forced,
        },
        rules,
        keywords,
    })
}

fn empty_policy() -> ResolvedPiiPolicy {
    ResolvedPiiPolicy {
        version: 3,
        source: ResolvedPiiPolicySource::default(),
        rules: Vec::new(),
        keywords: Vec::new(),
    }
}

/// The forced ids that are missing.
pub fn rejected_forced_policies(submitted: &[String], forced: &[String]) -> Vec<String> {
    forced
        .iter()
        .filter(|forced| !submitted.iter().any(|s| s == *forced))
        .cloned()
        .collect()
}

/// The policy to store.
pub fn policy_to_store(
    mut submitted: crate::config::PiiPolicyUserConfig,
    stored: Option<&crate::config::PiiPolicyUserConfig>,
    policies_locked: bool,
) -> crate::config::PiiPolicyUserConfig {
    if policies_locked {
        submitted.policies = stored.map(|p| p.policies.clone()).unwrap_or_default();
    }
    submitted
}

/// Checks the PII policy at boot.
pub fn check_pii_policy_at_boot() -> Result<(), String> {
    check_pii_policy_in(crate::consts::data_dir())
}

fn check_pii_policy_in(data_dir: &Path) -> Result<(), String> {
    crate::settings::limits_in(data_dir).map_err(|e| e.to_string())?;
    let managed = crate::settings::managed_pii_policy_in(data_dir).map_err(|e| e.to_string())?;
    let active = crate::settings::load_machine_in(data_dir)
        .ok()
        .and_then(|machine| machine.settings.active_project)
        .and_then(|project| crate::settings::load_in(data_dir, &project).ok());
    let selection = active.as_ref().map(|loaded| {
        (
            loaded.settings.policy.as_ref(),
            loaded.pii_policies_locked(),
        )
    });
    check_pii_selection(selection, managed.as_ref())
}

fn check_pii_selection(
    active: Option<(Option<&crate::config::PiiPolicyUserConfig>, bool)>,
    managed: Option<&crate::config::PiiPolicyUserConfig>,
) -> Result<(), String> {
    match (active, managed) {
        (Some((policy, locked)), _) => resolve_pii_policy(policy, locked)
            .map(|_| ())
            .map_err(|e| {
                if locked {
                    e
                } else {
                    format!("invalid local PII policy configuration (no organization policy involved): {e}")
                }
            }),
        (None, Some(managed)) => resolve_pii_policy(Some(managed), true).map(|_| ()),
        (None, None) => Ok(()),
    }
}

pub(crate) fn policy_config_dir_in(data_dir: &Path, project: &str) -> PathBuf {
    data_dir.join("policies").join(project)
}

/// The policy.json path inside the per-project policy dir.
pub fn policy_config_path_in(data_dir: &Path, project: &str) -> PathBuf {
    policy_config_dir_in(data_dir, project).join("policy.json")
}

pub(crate) fn policy_config_content(policy: &ResolvedPiiPolicy) -> anyhow::Result<String> {
    Ok(serde_json::to_string_pretty(policy)?)
}

pub(crate) fn write_policy_config_in(
    data_dir: &Path,
    project: &str,
    content: &str,
) -> anyhow::Result<()> {
    let dir = policy_config_dir_in(data_dir, project);
    speedwave_fs::ensure_owner_only_dir(&dir)?;
    speedwave_fs::write_restricted_file_atomic_if_changed(
        &policy_config_path_in(data_dir, project),
        content,
    )?;
    Ok(())
}

pub(crate) fn policy_state_digest(policy_content: &str, access_content: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(policy_content.as_bytes());
    hasher.update(b"\0access.json\0");
    hasher.update(access_content.as_bytes());
    speedwave_crypto::hex_encode(&hasher.finalize())
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;
    use crate::config::PiiPolicyUserConfig;

    fn flags(tokenize: bool, log: bool) -> RuleFlags {
        RuleFlags { tokenize, log }
    }

    fn keyword(m: &str, alias: &str, case_sensitive: bool) -> KeywordV3 {
        KeywordV3 {
            r#match: m.to_string(),
            alias: alias.to_string(),
            case_sensitive,
        }
    }

    fn own_rule(id: &str, pattern: &str, tokenize: bool, log: bool) -> OwnRuleV3 {
        OwnRuleV3 {
            id: id.to_string(),
            display_name: id.to_string(),
            patterns: vec![pattern.to_string()],
            validator: None,
            case_sensitive: true,
            tokenize,
            log,
        }
    }

    fn custom_policy(
        id: &str,
        categories: HashMap<String, RuleFlags>,
        rules: Vec<OwnRuleV3>,
        keywords: Vec<KeywordV3>,
    ) -> crate::config::PiiPolicyDefinition {
        crate::config::PiiPolicyDefinition {
            id: id.to_string(),
            name: id.to_string(),
            categories,
            rules,
            keywords,
        }
    }

    fn all_on_categories() -> HashMap<String, RuleFlags> {
        rule_library()
            .unwrap()
            .iter()
            .map(|r| (r.id.clone(), flags(true, false)))
            .collect()
    }

    #[test]
    fn rule_library_parses_and_has_seven_unique_rules() {
        let library = rule_library().unwrap();
        assert_eq!(library.len(), 7);
        let mut ids = HashSet::new();
        for r in library {
            assert!(
                ids.insert(r.id.clone()),
                "duplicate library rule id {}",
                r.id
            );
            for p in &r.patterns {
                validate_value_pattern(p).unwrap();
            }
        }
    }

    #[test]
    fn rule_library_matches_pii_engine_default_policy_rule_set() {
        let library = rule_library().unwrap();
        let engine_default: serde_json::Value =
            serde_json::from_str(&speedwave_pii_engine::default_policy_json()).unwrap();
        let engine_ids: HashSet<String> = engine_default["rules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect();
        let resolver_ids: HashSet<String> = library.iter().map(|r| r.id.clone()).collect();
        assert_eq!(resolver_ids, engine_ids);
    }

    #[test]
    fn rules_yaml_is_ssot_for_pii_categories() {
        let ids: Vec<&str> = rule_library()
            .unwrap()
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        assert!(ids.contains(&"EMAIL"), "EMAIL rule must exist");
        assert!(ids.contains(&"PESEL"), "PESEL rule must exist");
        assert!(ids.contains(&"NIP"), "NIP rule must exist");
        assert!(
            !ids.contains(&"SENSITIVE_FIELD"),
            "SENSITIVE_FIELD must not exist (removed in the v3 migration)"
        );
    }

    #[test]
    fn builtin_templates_parse_and_have_unique_non_custom_ids() {
        let templates = builtin_templates().unwrap();
        assert_eq!(templates.len(), 3);
        let mut ids = HashSet::new();
        for t in templates {
            assert_ne!(t.id, "custom");
            assert!(ids.insert(t.id.clone()), "duplicate template id {}", t.id);
            for r in &t.rules {
                for p in &r.patterns {
                    validate_value_pattern(p).unwrap();
                }
            }
        }
    }

    #[test]
    fn strict_template_matches_compiled_default() {
        let templates = builtin_templates().unwrap();
        let strict = templates.iter().find(|t| t.id == "strict").unwrap();
        assert_eq!(strict.categories, all_on_categories());
        let default = ResolvedPiiPolicy::default();
        let strict_resolved = resolve_pii_policy(
            Some(&PiiPolicyUserConfig {
                policies: vec!["strict".to_string()],
                ..Default::default()
            }),
            false,
        )
        .unwrap();
        assert_eq!(strict_resolved.rules, default.rules);
    }

    #[test]
    fn gdpr_and_ai_act_templates_have_expected_category_overrides() {
        let templates = builtin_templates().unwrap();
        let gdpr = templates.iter().find(|t| t.id == "gdpr-art32").unwrap();
        assert!(!gdpr.categories["API_KEY"].tokenize);
        assert!(gdpr.categories["NIP"].tokenize);

        let ai_act = templates.iter().find(|t| t.id == "eu-ai-act-art5").unwrap();
        assert!(!ai_act.categories["NIP"].tokenize);
        assert!(!ai_act.categories["API_KEY"].tokenize);
        assert!(ai_act.categories["EMAIL"].tokenize);
    }

    #[test]
    fn policy_template_rejects_unknown_top_level_field() {
        let yaml = r#"
version: 3
id: strict
name: "x"
description: "x"
categories: { EMAIL: {tokenize: true, log: false} }
rules: []
keywords: []
inherit: something
"#;
        let result: Result<PolicyTemplate, _> = serde_yaml_ng::from_str(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn policy_template_rejects_unknown_category_flag_pair_key() {
        let yaml = r#"
version: 3
id: strict
name: "x"
description: "x"
categories: { EMAIL: {tokenize: true, log: false, bogus: true} }
rules: []
keywords: []
"#;
        let result: Result<PolicyTemplate, _> = serde_yaml_ng::from_str(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn policy_template_rejects_unsupported_version() {
        let yaml = r#"
version: 2
id: strict
name: "x"
description: "x"
categories: { EMAIL: {tokenize: true, log: false} }
rules: []
keywords: []
"#;
        let template: PolicyTemplate = serde_yaml_ng::from_str(yaml).unwrap();
        let library_ids: HashSet<&str> = rule_library()
            .unwrap()
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        assert!(validate_template(&template, &library_ids).is_err());
    }

    #[test]
    fn policy_template_rejects_categories_referencing_unknown_rule_id() {
        let yaml = r#"
version: 3
id: strict
name: "x"
description: "x"
categories: { BOGUS_RULE: {tokenize: true, log: false} }
rules: []
keywords: []
"#;
        let template: PolicyTemplate = serde_yaml_ng::from_str(yaml).unwrap();
        let library_ids: HashSet<&str> = rule_library()
            .unwrap()
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        let err = validate_template(&template, &library_ids).unwrap_err();
        assert!(err.contains("BOGUS_RULE"));
    }

    #[test]
    fn pii_protection_is_active_with_the_detector_a_rule_or_an_unresolvable_policy() {
        assert!(!pii_protection_active(None));
        assert!(!pii_protection_active(
            Some(&PiiPolicyUserConfig::default())
        ));
        let detector = PiiPolicyUserConfig {
            pii_ner_enabled: Some(true),
            ..Default::default()
        };
        assert!(pii_protection_active(Some(&detector)));
        let chosen = PiiPolicyUserConfig {
            policies: vec!["gdpr-art32".to_string()],
            ..Default::default()
        };
        assert!(pii_protection_active(Some(&chosen)));
        let unknown = PiiPolicyUserConfig {
            policies: vec!["no-such-policy".to_string()],
            ..Default::default()
        };
        assert!(resolve_pii_policy(Some(&unknown), false).is_err());
        assert!(pii_protection_active(Some(&unknown)));
    }

    #[test]
    fn pii_protection_is_active_with_only_keywords_or_only_logging_rules() {
        let only = |def: crate::config::PiiPolicyDefinition| PiiPolicyUserConfig {
            policies: vec![def.id.clone()],
            custom_policies: vec![def],
            pii_ner_enabled: None,
        };
        let keywords = only(custom_policy(
            "acme",
            HashMap::new(),
            Vec::new(),
            vec![keyword("Acme Corp", "Client", true)],
        ));
        assert!(pii_protection_active(Some(&keywords)));
        let logging_rule = only(custom_policy(
            "acme",
            HashMap::new(),
            vec![own_rule("EMPLOYEE_ID", r"\d{3}", false, true)],
            Vec::new(),
        ));
        assert!(pii_protection_active(Some(&logging_rule)));
        let library_id = rule_library().unwrap()[0].id.clone();
        let logging_category = only(custom_policy(
            "acme",
            HashMap::from([(library_id, flags(false, true))]),
            Vec::new(),
            Vec::new(),
        ));
        assert!(pii_protection_active(Some(&logging_category)));
        let all_off = only(custom_policy(
            "acme",
            HashMap::new(),
            vec![own_rule("EMPLOYEE_ID", r"\d{3}", false, false)],
            Vec::new(),
        ));
        assert!(!pii_protection_active(Some(&all_off)));
    }

    fn data_dir_with_active_project(policies: &[&str]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        crate::settings::update_machine_in(tmp.path(), |machine| {
            machine.projects.push(crate::settings::RegisteredProject {
                name: "proj".to_string(),
                dir: "/tmp/proj".to_string(),
            });
            machine.active_project = Some("proj".to_string());
        })
        .unwrap();
        crate::settings::update_in(tmp.path(), "proj", |settings| {
            settings.policy = Some(PiiPolicyUserConfig {
                policies: policies.iter().map(|id| id.to_string()).collect(),
                ..Default::default()
            });
        })
        .unwrap();
        tmp
    }

    #[test]
    fn the_boot_check_fails_for_an_invalid_policy_of_the_active_project() {
        let tmp = data_dir_with_active_project(&["no-such-policy"]);
        let error = check_pii_policy_in(tmp.path()).unwrap_err();
        assert!(error.contains("no-such-policy"), "{error}");
        assert!(error.contains("no organization policy involved"), "{error}");
    }

    #[test]
    fn the_boot_check_validates_the_organization_policy_without_an_active_project() {
        let invalid = PiiPolicyUserConfig {
            policies: vec!["no-such-policy".into()],
            ..Default::default()
        };
        let error = check_pii_selection(None, Some(&invalid)).unwrap_err();
        assert!(error.contains("no-such-policy"), "{error}");
        assert!(
            !error.contains("no organization policy involved"),
            "{error}"
        );

        let valid = PiiPolicyUserConfig {
            policies: vec!["gdpr-art32".into()],
            ..Default::default()
        };
        assert!(check_pii_selection(None, Some(&valid)).is_ok());
        assert!(check_pii_selection(None, None).is_ok());
    }

    #[test]
    fn the_boot_check_names_a_policy_the_organization_sets_for_the_active_project_as_organization_policy(
    ) {
        let invalid = PiiPolicyUserConfig {
            policies: vec!["no-such-policy".into()],
            ..Default::default()
        };
        let error = check_pii_selection(Some((Some(&invalid), true)), None).unwrap_err();
        assert!(
            !error.contains("no organization policy involved"),
            "{error}"
        );
        let error = check_pii_selection(Some((Some(&invalid), false)), None).unwrap_err();
        assert!(error.contains("no organization policy involved"), "{error}");
    }

    #[test]
    fn the_boot_check_passes_for_a_valid_policy_and_for_a_fresh_data_dir() {
        let tmp = data_dir_with_active_project(&["gdpr-art32"]);
        assert!(check_pii_policy_in(tmp.path()).is_ok());
        let fresh = tempfile::tempdir().unwrap();
        assert!(check_pii_policy_in(fresh.path()).is_ok());
    }

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_string()).collect()
    }

    #[test]
    fn a_forced_policy_resent_as_enabled_is_not_rejected() {
        let submitted = ids(&["gdpr-art32", "my-own"]);
        assert!(rejected_forced_policies(&submitted, &ids(&["gdpr-art32"])).is_empty());
    }

    #[test]
    fn dropping_a_forced_policy_is_rejected_by_name() {
        let submitted = ids(&["my-own"]);
        assert_eq!(
            rejected_forced_policies(&submitted, &ids(&["gdpr-art32", "eu-ai-act-art5"])),
            ids(&["gdpr-art32", "eu-ai-act-art5"])
        );
    }

    #[test]
    fn no_forced_policies_rejects_nothing() {
        assert!(rejected_forced_policies(&[], &[]).is_empty());
    }

    #[test]
    fn a_policy_save_stores_the_submitted_policies() {
        let submitted = PiiPolicyUserConfig {
            policies: ids(&["strict"]),
            ..Default::default()
        };

        let stored = policy_to_store(submitted, None, false);

        assert_eq!(stored.policies, ids(&["strict"]));
    }

    #[test]
    fn a_policy_save_under_an_organization_lock_keeps_the_stored_policies() {
        let submitted = PiiPolicyUserConfig {
            policies: ids(&["strict"]),
            pii_ner_enabled: Some(true),
            ..Default::default()
        };
        let stored = PiiPolicyUserConfig {
            policies: ids(&["gdpr-art32"]),
            ..Default::default()
        };

        let kept = policy_to_store(submitted, Some(&stored), true);

        assert_eq!(kept.policies, ids(&["gdpr-art32"]));
        assert_eq!(kept.pii_ner_enabled, Some(true));
    }

    #[test]
    fn resolve_with_no_user_is_the_empty_policy() {
        let resolved = resolve_pii_policy(None, false).unwrap();
        assert_eq!(resolved.version, 3);
        assert!(resolved.rules.is_empty());
        assert!(resolved.keywords.is_empty());
        assert_eq!(
            resolved.source,
            ResolvedPiiPolicySource {
                policies: Vec::new(),
                forced: Vec::new(),
            }
        );
    }

    #[test]
    fn the_empty_policy_compiles_to_engine_noop() {
        let resolved = resolve_pii_policy(None, false).unwrap();
        let compiled =
            speedwave_pii_engine::compile_policy_v3(&serde_json::to_string(&resolved).unwrap())
                .expect("empty policy must be a valid v3 document for the engine");
        assert!(compiled.keywords().is_empty());
        assert!(compiled.rules().is_empty());
    }

    #[test]
    fn user_config_without_policies_resolves_the_empty_policy() {
        let user = PiiPolicyUserConfig {
            pii_ner_enabled: Some(true),
            ..Default::default()
        };
        let resolved = resolve_pii_policy(Some(&user), false).unwrap();
        assert!(resolved.rules.is_empty());
        assert!(resolved.keywords.is_empty());
    }

    #[test]
    fn a_policy_list_locked_by_the_organization_is_reported_as_forced() {
        let user = PiiPolicyUserConfig {
            policies: vec!["gdpr-art32".to_string()],
            ..Default::default()
        };
        let resolved = resolve_pii_policy(Some(&user), true).unwrap();
        assert!(resolved.rules.iter().any(|r| r.id == "NIP" && r.tokenize));
        assert_eq!(
            resolved.source,
            ResolvedPiiPolicySource {
                policies: vec!["gdpr-art32".to_string()],
                forced: vec!["gdpr-art32".to_string()],
            }
        );
    }

    #[test]
    fn default_policy_tokenizes_every_library_rule() {
        let default = ResolvedPiiPolicy::default();
        assert_eq!(default.rules.len(), rule_library().unwrap().len());
        assert!(default.rules.iter().all(|r| r.tokenize && !r.log));
        assert!(default.keywords.is_empty());
    }

    #[test]
    fn resolve_pii_ner_follows_the_user_opt_in() {
        let user_on = PiiPolicyUserConfig {
            pii_ner_enabled: Some(true),
            ..Default::default()
        };
        let user_off = PiiPolicyUserConfig {
            pii_ner_enabled: Some(false),
            ..Default::default()
        };
        let unset = PiiPolicyUserConfig::default();

        assert!(resolve_pii_ner(Some(&user_on)));
        assert!(!resolve_pii_ner(Some(&user_off)));
        assert!(!resolve_pii_ner(Some(&unset)), "an absent switch is off");
        assert!(!resolve_pii_ner(None));
    }

    #[test]
    fn the_checked_detector_switch_reports_unreadable_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert!(!pii_ner_enabled_for_project_in(dir, "proj").unwrap());
        crate::settings::update_machine_in(dir, |machine| {
            machine.projects.push(crate::settings::RegisteredProject {
                name: "proj".to_string(),
                dir: "/tmp/proj".to_string(),
            });
        })
        .unwrap();
        crate::settings::update_in(dir, "proj", |settings| {
            settings.policy = Some(PiiPolicyUserConfig {
                pii_ner_enabled: Some(true),
                ..Default::default()
            });
        })
        .unwrap();
        assert!(pii_ner_enabled_for_project_in(dir, "proj").unwrap());
        assert!(!pii_ner_enabled_for_project_in(dir, "other").unwrap());
        std::fs::write(dir.join("projects/proj/settings.json"), "{not json").unwrap();
        assert!(pii_ner_enabled_for_project_in(dir, "proj").is_err());
    }

    #[test]
    fn resolve_with_known_template_id_uses_its_categories() {
        let user = PiiPolicyUserConfig {
            policies: vec!["gdpr-art32".to_string()],
            ..Default::default()
        };
        let resolved = resolve_pii_policy(Some(&user), false).unwrap();
        assert!(!resolved.rules.iter().any(|r| r.id == "API_KEY"));
        assert_eq!(
            resolved.source,
            ResolvedPiiPolicySource {
                policies: vec!["gdpr-art32".to_string()],
                forced: Vec::new(),
            }
        );
    }

    #[test]
    fn resolve_with_unknown_user_policy_id_errs_naming_it() {
        let user = PiiPolicyUserConfig {
            policies: vec!["totally-bogus-template".to_string()],
            ..Default::default()
        };
        let err = resolve_pii_policy(Some(&user), false).unwrap_err();
        assert!(err.contains("totally-bogus-template"));
    }

    #[test]
    fn resolve_custom_policy_colliding_with_builtin_id_errs() {
        let user = PiiPolicyUserConfig {
            policies: vec!["strict".to_string()],
            custom_policies: vec![custom_policy(
                "strict",
                all_on_categories(),
                Vec::new(),
                Vec::new(),
            )],
            pii_ner_enabled: None,
        };
        assert!(resolve_pii_policy(Some(&user), false).is_err());
    }

    #[test]
    fn resolve_duplicate_custom_policy_ids_errs() {
        let def = custom_policy("acme", HashMap::new(), Vec::new(), Vec::new());
        let user = PiiPolicyUserConfig {
            policies: vec!["acme".to_string()],
            custom_policies: vec![def.clone(), def],
            pii_ner_enabled: None,
        };
        assert!(resolve_pii_policy(Some(&user), false).is_err());
    }

    #[test]
    fn resolve_categories_are_ored_per_rule_across_the_effective_set() {
        let user = PiiPolicyUserConfig {
            policies: vec!["gdpr-art32".to_string(), "eu-ai-act-art5".to_string()],
            ..Default::default()
        };
        let resolved = resolve_pii_policy(Some(&user), false).unwrap();
        assert!(
            resolved.rules.iter().any(|r| r.id == "NIP"),
            "on in gdpr-art32"
        );
        assert!(
            !resolved.rules.iter().any(|r| r.id == "API_KEY"),
            "off in both — OR must not invent a true"
        );
        assert!(resolved.rules.iter().any(|r| r.id == "EMAIL"), "on in both");
    }

    #[test]
    fn resolve_own_rules_with_same_id_and_definition_merge_flags_with_or() {
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string(), "b".to_string()],
            custom_policies: vec![
                custom_policy(
                    "a",
                    HashMap::new(),
                    vec![own_rule("EMPLOYEE_ID", r"\d{3}", true, false)],
                    Vec::new(),
                ),
                custom_policy(
                    "b",
                    HashMap::new(),
                    vec![own_rule("EMPLOYEE_ID", r"\d{3}", false, true)],
                    Vec::new(),
                ),
            ],
            pii_ner_enabled: None,
        };
        let resolved = resolve_pii_policy(Some(&user), false).unwrap();
        let rule = resolved
            .rules
            .iter()
            .find(|r| r.id == "EMPLOYEE_ID")
            .unwrap();
        assert!(rule.tokenize);
        assert!(rule.log);
    }

    #[test]
    fn resolve_own_rules_with_same_id_but_different_pattern_errs() {
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string(), "b".to_string()],
            custom_policies: vec![
                custom_policy(
                    "a",
                    HashMap::new(),
                    vec![own_rule("EMPLOYEE_ID", r"\d{3}", true, false)],
                    Vec::new(),
                ),
                custom_policy(
                    "b",
                    HashMap::new(),
                    vec![own_rule("EMPLOYEE_ID", r"\d{4}", true, false)],
                    Vec::new(),
                ),
            ],
            pii_ner_enabled: None,
        };
        let err = resolve_pii_policy(Some(&user), false).unwrap_err();
        assert!(err.contains("EMPLOYEE_ID"));
    }

    #[test]
    fn resolve_own_rule_colliding_with_library_id_errs() {
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string()],
            custom_policies: vec![custom_policy(
                "a",
                HashMap::new(),
                vec![own_rule("EMAIL", r"x{3}", true, false)],
                Vec::new(),
            )],
            pii_ner_enabled: None,
        };
        let err = resolve_pii_policy(Some(&user), false).unwrap_err();
        assert!(err.contains("EMAIL"));
    }

    #[test]
    fn resolve_errs_on_an_unusable_stored_own_rule_pattern() {
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string()],
            custom_policies: vec![custom_policy(
                "a",
                HashMap::new(),
                vec![own_rule("BAD_ID", "(a+)+", true, false)],
                Vec::new(),
            )],
            pii_ner_enabled: None,
        };
        assert!(resolve_pii_policy(Some(&user), false).is_err());
    }

    #[test]
    fn resolve_categories_referencing_unknown_rule_id_errs() {
        let mut categories = HashMap::new();
        categories.insert("NOT_A_RULE".to_string(), flags(true, false));
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string()],
            custom_policies: vec![custom_policy("a", categories, Vec::new(), Vec::new())],
            pii_ner_enabled: None,
        };
        let err = resolve_pii_policy(Some(&user), false).unwrap_err();
        assert!(err.contains("NOT_A_RULE"));
    }

    #[test]
    fn resolve_merges_keywords_from_multiple_policies() {
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string(), "b".to_string()],
            custom_policies: vec![
                custom_policy(
                    "a",
                    HashMap::new(),
                    Vec::new(),
                    vec![keyword("Coca-Cola", "Brandex", true)],
                ),
                custom_policy(
                    "b",
                    HashMap::new(),
                    Vec::new(),
                    vec![keyword("Calgon", "Solvex", false)],
                ),
            ],
            pii_ner_enabled: None,
        };
        let resolved = resolve_pii_policy(Some(&user), false).unwrap();
        assert_eq!(resolved.keywords.len(), 2);
        assert!(resolved
            .keywords
            .iter()
            .any(|k| k.r#match == "Coca-Cola" && k.alias == "Brandex"));
        assert!(resolved
            .keywords
            .iter()
            .any(|k| k.r#match == "Calgon" && k.alias == "Solvex" && !k.case_sensitive));
    }

    #[test]
    fn resolve_deduplicates_identical_keywords_across_policies() {
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string(), "b".to_string()],
            custom_policies: vec![
                custom_policy(
                    "a",
                    HashMap::new(),
                    Vec::new(),
                    vec![keyword("Coca-Cola", "Brandex", true)],
                ),
                custom_policy(
                    "b",
                    HashMap::new(),
                    Vec::new(),
                    vec![keyword("Coca-Cola", "Brandex", true)],
                ),
            ],
            pii_ner_enabled: None,
        };
        let resolved = resolve_pii_policy(Some(&user), false).unwrap();
        assert_eq!(resolved.keywords.len(), 1);
    }

    #[test]
    fn resolve_same_match_different_alias_across_policies_errs() {
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string(), "b".to_string()],
            custom_policies: vec![
                custom_policy(
                    "a",
                    HashMap::new(),
                    Vec::new(),
                    vec![keyword("Coca-Cola", "Brandex", true)],
                ),
                custom_policy(
                    "b",
                    HashMap::new(),
                    Vec::new(),
                    vec![keyword("Coca-Cola", "Fizzex", true)],
                ),
            ],
            pii_ner_enabled: None,
        };
        let err = resolve_pii_policy(Some(&user), false).unwrap_err();
        assert!(err.contains("Coca-Cola"));
    }

    #[test]
    fn resolve_duplicate_alias_across_policies_errs() {
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string(), "b".to_string()],
            custom_policies: vec![
                custom_policy(
                    "a",
                    HashMap::new(),
                    Vec::new(),
                    vec![keyword("Coca-Cola", "Brandex", true)],
                ),
                custom_policy(
                    "b",
                    HashMap::new(),
                    Vec::new(),
                    vec![keyword("Calgon", "Brandex", true)],
                ),
            ],
            pii_ner_enabled: None,
        };
        let err = resolve_pii_policy(Some(&user), false).unwrap_err();
        assert!(err.contains("Brandex"));
    }

    #[test]
    fn resolve_alias_colliding_with_another_keywords_match_errs() {
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string(), "b".to_string()],
            custom_policies: vec![
                custom_policy(
                    "a",
                    HashMap::new(),
                    Vec::new(),
                    vec![keyword("Coca-Cola", "Brandex", true)],
                ),
                custom_policy(
                    "b",
                    HashMap::new(),
                    Vec::new(),
                    vec![keyword("Brandex", "Otherex", true)],
                ),
            ],
            pii_ner_enabled: None,
        };
        let err = resolve_pii_policy(Some(&user), false).unwrap_err();
        assert!(err.contains("Brandex"));
    }

    #[test]
    fn resolve_validates_keyword_match_min_length() {
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string()],
            custom_policies: vec![custom_policy(
                "a",
                HashMap::new(),
                Vec::new(),
                vec![keyword("ab", "xyzalias", true)],
            )],
            pii_ner_enabled: None,
        };
        let err = resolve_pii_policy(Some(&user), false).unwrap_err();
        assert!(err.contains("match"));
    }

    #[test]
    fn resolve_validates_keyword_alias_format() {
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string()],
            custom_policies: vec![custom_policy(
                "a",
                HashMap::new(),
                Vec::new(),
                vec![keyword("secretco", "123bad", true)],
            )],
            pii_ner_enabled: None,
        };
        let err = resolve_pii_policy(Some(&user), false).unwrap_err();
        assert!(err.contains("alias"));
    }

    #[test]
    fn resolve_validates_keyword_match_and_alias_differ() {
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string()],
            custom_policies: vec![custom_policy(
                "a",
                HashMap::new(),
                Vec::new(),
                vec![keyword("secret", "secret", true)],
            )],
            pii_ner_enabled: None,
        };
        let err = resolve_pii_policy(Some(&user), false).unwrap_err();
        assert!(err.contains("differ"));
    }

    #[test]
    fn resolve_enforces_keyword_count_limit() {
        let keywords: Vec<KeywordV3> = (0..crate::consts::PII_MAX_KEYWORDS + 1)
            .map(|i| keyword(&format!("needle-{i}"), &format!("alias{i}"), true))
            .collect();
        let user = PiiPolicyUserConfig {
            policies: vec!["a".to_string()],
            custom_policies: vec![custom_policy("a", HashMap::new(), Vec::new(), keywords)],
            pii_ner_enabled: None,
        };
        let err = resolve_pii_policy(Some(&user), false).unwrap_err();
        assert!(err.contains("too many keywords"));
    }

    #[test]
    fn policy_json_v3_includes_keywords_and_compiles_in_the_engine() {
        let user = PiiPolicyUserConfig {
            policies: vec!["strict".to_string(), "custom".to_string()],
            custom_policies: vec![custom_policy(
                "custom",
                HashMap::new(),
                Vec::new(),
                vec![keyword("Coca-Cola", "Brandex", true)],
            )],
            pii_ner_enabled: None,
        };
        let resolved = resolve_pii_policy(Some(&user), false).unwrap();
        let json = serde_json::to_value(&resolved).unwrap();
        assert_eq!(json["version"], 3);
        assert!(json["rules"].is_array());
        assert!(json["keywords"].is_array());
        for kw in json["keywords"].as_array().unwrap() {
            assert!(kw.get("match").is_some());
            assert!(kw.get("alias").is_some());
            assert!(kw.get("caseSensitive").is_some());
        }

        let compiled =
            speedwave_pii_engine::compile_policy_v3(&serde_json::to_string(&resolved).unwrap())
                .expect("resolver output must be a valid v3 document for the engine");
        assert_eq!(compiled.keywords().len(), 1);
        assert_eq!(compiled.keywords()[0].match_text, "Coca-Cola");
        assert_eq!(compiled.keywords()[0].alias, "Brandex");
    }

    #[test]
    fn resolved_pii_policy_json_round_trips_and_uses_camel_case() {
        let user = PiiPolicyUserConfig {
            policies: vec!["gdpr-art32".to_string(), "custom".to_string()],
            custom_policies: vec![custom_policy(
                "custom",
                HashMap::new(),
                vec![own_rule("EMPLOYEE_ID", r"\bEMP-\d{4,8}\b", true, false)],
                vec![keyword("Coca-Cola", "Brandex", true)],
            )],
            pii_ner_enabled: None,
        };
        let resolved = resolve_pii_policy(Some(&user), false).unwrap();

        let value = serde_json::to_value(&resolved).unwrap();
        assert_eq!(value["version"], 3);
        assert!(value.get("rules").is_some());
        assert!(value.get("keywords").is_some());
        assert!(value.get("categories").is_none());
        assert!(value.get("customPatterns").is_none());
        assert!(value.get("sensitiveKeys").is_none());
        let employee_id = value["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "EMPLOYEE_ID")
            .unwrap();
        assert_eq!(employee_id["displayName"], "EMPLOYEE_ID");
        assert_eq!(employee_id["tokenize"], true);
        assert_eq!(employee_id["log"], false);
        assert_eq!(
            value["source"]["policies"],
            serde_json::json!(["gdpr-art32", "custom"])
        );
        assert_eq!(value["source"]["forced"], serde_json::json!([]));

        let default_value = serde_json::to_value(resolve_pii_policy(None, false).unwrap()).unwrap();
        assert_eq!(default_value["source"]["policies"], serde_json::json!([]));

        let round_tripped: ResolvedPiiPolicy = serde_json::from_value(value).unwrap();
        assert_eq!(round_tripped, resolved);
    }

    #[test]
    fn validate_value_pattern_accepts_a_realistic_pattern() {
        assert!(validate_value_pattern(r"\bEMP-\d{4,8}\b").is_ok());
    }

    #[test]
    fn validate_value_pattern_rejects_empty() {
        assert!(validate_value_pattern("").is_err());
    }

    #[test]
    fn validate_value_pattern_rejects_under_min_length() {
        assert!(validate_value_pattern("ab").is_err());
        assert!(validate_value_pattern(&"a".repeat(PII_PATTERN_MIN_LEN - 1)).is_err());
    }

    #[test]
    fn validate_value_pattern_rejects_over_max_length() {
        let huge = "a".repeat(crate::consts::PII_MAX_PATTERN_LENGTH + 1);
        let err = validate_value_pattern(&huge).unwrap_err();
        assert!(err.contains(&crate::consts::PII_MAX_PATTERN_LENGTH.to_string()));
    }

    #[test]
    fn validate_value_pattern_rejects_empty_string_match() {
        let err = validate_value_pattern(r"\d*").unwrap_err();
        assert!(err.contains("empty string"));
        assert!(validate_value_pattern("a*b*").is_err());
    }

    #[test]
    fn validate_value_pattern_rejects_uncompilable_syntax() {
        assert!(validate_value_pattern("(").is_err());
    }

    #[test]
    fn validate_value_pattern_rejects_backreferences_and_lookaround() {
        assert!(validate_value_pattern(r"(a)\1").is_err());
        assert!(validate_value_pattern("(?=a)b").is_err());
    }

    #[test]
    fn validate_value_pattern_rejects_simple_nested_quantifier() {
        assert!(validate_value_pattern("(a+)+").is_err());
        assert!(validate_value_pattern("(a*)*").is_err());
        assert!(validate_value_pattern("(a{2,})+").is_err());
    }

    #[test]
    fn validate_value_pattern_rejects_nested_group_form() {
        assert!(validate_value_pattern("((a+)b)+").is_err());
    }

    #[test]
    fn validate_value_pattern_accepts_single_level_group_repeat() {
        assert!(validate_value_pattern("(ab)+").is_ok());
        assert!(validate_value_pattern("(a+)").is_ok());
        assert!(validate_value_pattern("a+b+").is_ok());
        assert!(validate_value_pattern("(?:abc)+").is_ok());
    }

    #[test]
    fn validate_value_pattern_accepts_group_quantifier_bound_at_the_cap() {
        assert!(validate_value_pattern("(ab){1,128}").is_ok());
        assert!(validate_value_pattern("(ab){128}").is_ok());
    }

    #[test]
    fn validate_value_pattern_rejects_group_quantifier_bound_over_the_cap() {
        let err = validate_value_pattern("(ab){129}").unwrap_err();
        assert!(err.contains("128"));
        assert!(validate_value_pattern("(?:x){200,300}").is_err());
        assert!(validate_value_pattern("(a|b){0,129}").is_err());
    }

    #[test]
    fn validate_value_pattern_exempts_atom_and_char_class_quantifiers_from_the_cap() {
        assert!(validate_value_pattern("a{129}").is_ok());
        assert!(validate_value_pattern("[a-z]{1,255}").is_ok());
        assert!(validate_value_pattern(r"\d{200}").is_ok());
    }

    #[test]
    fn validate_value_pattern_ignores_braces_in_char_class_or_escaped() {
        assert!(validate_value_pattern(r"[a{300}]bbb").is_ok());
        assert!(validate_value_pattern(r"a\{300,999\}bbb").is_ok());
    }

    #[test]
    fn builtin_templates_have_no_pattern_exceeding_the_quantifier_cap() {
        for template in builtin_templates().unwrap() {
            for r in &template.rules {
                for p in &r.patterns {
                    assert!(validate_value_pattern(p).is_ok());
                }
            }
        }
    }

    #[test]
    fn validate_user_policy_config_rejects_too_many_rules() {
        let rules: Vec<OwnRuleV3> = (0..crate::consts::PII_MAX_RULES + 1)
            .map(|i| own_rule(&format!("RULE_{i}"), r"\d{3}", true, false))
            .collect();
        let cfg = PiiPolicyUserConfig {
            policies: vec!["custom".to_string()],
            custom_policies: vec![custom_policy("custom", HashMap::new(), rules, Vec::new())],
            pii_ner_enabled: None,
        };
        assert!(validate_user_policy_config(&cfg).is_err());
    }

    #[test]
    fn validate_user_policy_config_rejects_duplicate_rule_ids() {
        let cfg = PiiPolicyUserConfig {
            policies: vec!["custom".to_string()],
            custom_policies: vec![custom_policy(
                "custom",
                HashMap::new(),
                vec![
                    own_rule("DUP", r"\d{3}", true, false),
                    own_rule("DUP", r"\d{4}", true, false),
                ],
                Vec::new(),
            )],
            pii_ner_enabled: None,
        };
        assert!(validate_user_policy_config(&cfg).is_err());
    }

    #[test]
    fn validate_user_policy_config_rejects_over_length_display_name() {
        let mut rule = own_rule("EMPLOYEE_ID", r"\d{3}", true, false);
        rule.display_name = "a".repeat(PII_RULE_NAME_MAX_LEN + 1);
        let cfg = PiiPolicyUserConfig {
            policies: vec!["custom".to_string()],
            custom_policies: vec![custom_policy(
                "custom",
                HashMap::new(),
                vec![rule],
                Vec::new(),
            )],
            pii_ner_enabled: None,
        };
        let err = validate_user_policy_config(&cfg).unwrap_err();
        assert!(err.contains("display name exceeds"));
    }

    #[test]
    fn validate_user_policy_config_accepts_max_length_display_name() {
        let mut rule = own_rule("EMPLOYEE_ID", r"\d{3}", true, false);
        rule.display_name = "a".repeat(PII_RULE_NAME_MAX_LEN);
        let cfg = PiiPolicyUserConfig {
            policies: vec!["custom".to_string()],
            custom_policies: vec![custom_policy(
                "custom",
                HashMap::new(),
                vec![rule],
                Vec::new(),
            )],
            pii_ner_enabled: None,
        };
        assert!(validate_user_policy_config(&cfg).is_ok());
    }

    #[test]
    fn validate_user_policy_config_rejects_too_many_keywords() {
        let keywords: Vec<KeywordV3> = (0..crate::consts::PII_MAX_KEYWORDS + 1)
            .map(|i| keyword(&format!("needle-{i}"), &format!("alias{i}"), true))
            .collect();
        let cfg = PiiPolicyUserConfig {
            policies: vec!["custom".to_string()],
            custom_policies: vec![custom_policy(
                "custom",
                HashMap::new(),
                Vec::new(),
                keywords,
            )],
            pii_ner_enabled: None,
        };
        assert!(validate_user_policy_config(&cfg).is_err());
    }

    #[test]
    fn validate_user_policy_config_accepts_well_formed_config() {
        let cfg = PiiPolicyUserConfig {
            policies: vec!["strict".to_string(), "custom".to_string()],
            custom_policies: vec![custom_policy(
                "custom",
                HashMap::new(),
                vec![own_rule("EMPLOYEE_ID", r"\bEMP-\d{4,8}\b", true, false)],
                vec![keyword("Coca-Cola", "Brandex", true)],
            )],
            pii_ner_enabled: None,
        };
        assert!(validate_user_policy_config(&cfg).is_ok());
    }

    #[test]
    fn validate_user_policy_config_rejects_policy_referencing_unknown_id() {
        let cfg = PiiPolicyUserConfig {
            policies: vec!["totally-bogus".to_string()],
            custom_policies: Vec::new(),
            pii_ner_enabled: None,
        };
        let err = validate_user_policy_config(&cfg).unwrap_err();
        assert!(err.contains("totally-bogus"));
    }

    #[test]
    fn validate_user_policy_config_rejects_custom_policy_id_colliding_with_builtin() {
        let cfg = PiiPolicyUserConfig {
            policies: vec!["strict".to_string()],
            custom_policies: vec![custom_policy(
                "strict",
                HashMap::new(),
                Vec::new(),
                Vec::new(),
            )],
            pii_ner_enabled: None,
        };
        assert!(validate_user_policy_config(&cfg).is_err());
    }

    #[test]
    fn validate_user_policy_config_rejects_duplicate_custom_policy_ids() {
        let def = custom_policy("acme", HashMap::new(), Vec::new(), Vec::new());
        let cfg = PiiPolicyUserConfig {
            policies: vec!["acme".to_string()],
            custom_policies: vec![def.clone(), def],
            pii_ner_enabled: None,
        };
        assert!(validate_user_policy_config(&cfg).is_err());
    }

    #[test]
    fn validate_user_policy_config_rejects_categories_referencing_unknown_rule_id() {
        let mut categories = HashMap::new();
        categories.insert("NOT_A_RULE".to_string(), flags(true, false));
        let cfg = PiiPolicyUserConfig {
            policies: vec!["custom".to_string()],
            custom_policies: vec![custom_policy("custom", categories, Vec::new(), Vec::new())],
            pii_ner_enabled: None,
        };
        let err = validate_user_policy_config(&cfg).unwrap_err();
        assert!(err.contains("NOT_A_RULE"));
    }

    #[test]
    fn policy_dir_and_path_layout() {
        assert_eq!(
            policy_config_dir_in(Path::new("/data"), "proj"),
            Path::new("/data/policies/proj")
        );
        assert_eq!(
            policy_config_path_in(Path::new("/data"), "proj"),
            Path::new("/data/policies/proj/policy.json")
        );
    }

    #[test]
    fn write_policy_config_matches_pinned_contract_shape() {
        let tmp = tempfile::tempdir().unwrap();
        let mut api_key_off = HashMap::new();
        for rule in rule_library().unwrap() {
            api_key_off.insert(rule.id.clone(), flags(rule.id != "API_KEY", false));
        }
        let mut rule = own_rule("EMPLOYEE_ID", r"\bEMP-\d{4,8}\b", true, false);
        rule.display_name = "Employee ID".to_string();
        let user = PiiPolicyUserConfig {
            policies: vec!["gdpr-art32".to_string(), "custom".to_string()],
            custom_policies: vec![custom_policy(
                "custom",
                api_key_off,
                vec![rule],
                vec![keyword("Coca-Cola", "Brandex", true)],
            )],
            pii_ner_enabled: None,
        };
        let policy = resolve_pii_policy(Some(&user), false).unwrap();
        write_policy_config_in(tmp.path(), "proj", &policy_config_content(&policy).unwrap())
            .unwrap();

        let path = policy_config_path_in(tmp.path(), "proj");
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["version"], 3);
        assert_eq!(
            v["source"]["policies"],
            serde_json::json!(["gdpr-art32", "custom"])
        );
        assert_eq!(v["source"]["forced"], serde_json::json!([]));
        assert!(!v["rules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "API_KEY"));
        let employee_id = v["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "EMPLOYEE_ID")
            .unwrap();
        assert_eq!(employee_id["displayName"], "Employee ID");
        assert_eq!(employee_id["tokenize"], true);
        assert_eq!(v["keywords"][0]["match"], "Coca-Cola");
        assert_eq!(v["keywords"][0]["alias"], "Brandex");
        assert!(v.get("categories").is_none());
        assert!(v.get("customPatterns").is_none());
        assert!(v.get("sensitiveKeys").is_none());
    }

    #[test]
    fn write_policy_config_is_owner_only() {
        let tmp = tempfile::tempdir().unwrap();
        write_policy_config_in(
            tmp.path(),
            "proj",
            &policy_config_content(&ResolvedPiiPolicy::default()).unwrap(),
        )
        .unwrap();
        let path = policy_config_path_in(tmp.path(), "proj");
        assert!(path.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "policy.json must be owner-only");
            let dir_mode = std::fs::metadata(policy_config_dir_in(tmp.path(), "proj"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700, "policy dir must be owner-only");
        }
    }

    #[test]
    fn policy_state_digest_changes_with_content_and_is_stable_otherwise() {
        let access = "{}";
        let d1 = policy_state_digest(
            &policy_config_content(&ResolvedPiiPolicy::default()).unwrap(),
            access,
        );
        assert_eq!(d1.len(), 64);
        assert!(d1.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(
            d1,
            policy_state_digest(
                &policy_config_content(&ResolvedPiiPolicy::default()).unwrap(),
                access
            )
        );

        let mut other = ResolvedPiiPolicy::default();
        other.rules.retain(|r| r.id != "EMAIL");
        let d2 = policy_state_digest(&policy_config_content(&other).unwrap(), access);
        assert_ne!(d1, d2, "changed policy content must change the digest");
    }

    #[test]
    fn policy_state_digest_covers_access_json() {
        let policy = policy_config_content(&ResolvedPiiPolicy::default()).unwrap();
        let full = crate::access_policy::access_config_content(&Default::default()).unwrap();
        let read_only =
            crate::access_policy::access_config_content(&speedwave_access_policy::AccessPolicy {
                default: speedwave_access_policy::AccessMode::ReadOnly,
                services: Default::default(),
            })
            .unwrap();
        assert_ne!(
            policy_state_digest(&policy, &full),
            policy_state_digest(&policy, &read_only)
        );
        assert_eq!(
            policy_state_digest(&policy, &full),
            policy_state_digest(&policy, &full)
        );
    }

    #[test]
    fn policy_state_digest_matches_the_hash_of_the_written_files() {
        use sha2::{Digest, Sha256};
        let tmp = tempfile::tempdir().unwrap();
        let policy = policy_config_content(&ResolvedPiiPolicy::default()).unwrap();
        let access = crate::access_policy::access_config_content(&Default::default()).unwrap();
        write_policy_config_in(tmp.path(), "proj", &policy).unwrap();
        crate::access_policy::write_access_config_in(tmp.path(), "proj", &access).unwrap();

        let mut hasher = Sha256::new();
        hasher.update(std::fs::read(policy_config_path_in(tmp.path(), "proj")).unwrap());
        hasher.update(b"\0access.json\0");
        hasher.update(
            std::fs::read(crate::access_policy::access_config_path_in(
                tmp.path(),
                "proj",
            ))
            .unwrap(),
        );
        assert_eq!(
            speedwave_crypto::hex_encode(&hasher.finalize()),
            policy_state_digest(&policy, &access)
        );
    }
}
