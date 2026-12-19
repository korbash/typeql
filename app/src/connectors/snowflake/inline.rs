//! Consumer-local expansion. Only addresses in the pinned owner's inventory
//! can name a projection. SQL from the client never supplies a recipe.
use super::{lit, placement, program, provision, quote, table, ty, Program, Result};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use typeql_protocol::{
    read_manifest::{generation_table, ReadManifest},
    refresh::{
        fingerprint, Address, Definition, Discovery, HistorySchema, RefreshPlan, SchemaProfile,
    },
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Recipe {
    pub definition: Definition,
    pub formats: BTreeMap<u64, HistorySchema>,
    pub query: Option<String>,
    pub check: Option<String>,
}

impl Recipe {
    pub(crate) fn matches(&self, plan: &RefreshPlan) -> bool {
        self.definition == plan.definition
            && self.query == plan.view_query
            && self.check == plan.view_check
    }
    fn validate(&self, input: &str) -> Result<()> {
        let d = &self.definition;
        d.validate()?;
        if !d.view || d.history.is_some() != d.input.is_some() {
            return Err("invalid inline definition".into());
        }
        if let Some(source) = &d.input {
            if d.address.database == typeql_protocol::read_manifest::HISTORY_DOMAIN
                && d.address != typeql_protocol::read_manifest::stream(source)
            {
                return Err("invalid history input key".into());
            }
            if source.database != input
                || self.query.is_some()
                || self.check.is_some()
                || self.formats.is_empty()
            {
                return Err("invalid inline history".into());
            }
            for (id, schema) in &self.formats {
                if *id == 0 || schema.address.database != input {
                    return Err("unapproved history format".into());
                }
                d.validate_history_schema(schema, SchemaProfile::Snowflake)?;
            }
            if self
                .formats
                .values()
                .map(|s| s.version)
                .collect::<BTreeSet<_>>()
                != d.history
                    .as_ref()
                    .unwrap()
                    .branches
                    .keys()
                    .copied()
                    .collect()
            {
                return Err("incomplete inline history".into());
            }
        } else if !self.formats.is_empty()
            || self.query.is_none()
            || self
                .query
                .iter()
                .chain(&self.check)
                .any(|s| !program::one_query(trim(s)))
        {
            return Err("invalid inline query".into());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Mapping {
    writer: Address,
    reader: Address,
    #[serde(default)]
    view: Option<Proof>,
    #[serde(default)]
    binding: Option<String>,
}
#[derive(Deserialize)]
struct Proof {
    recipe: Recipe,
    definition: String,
    formats: BTreeMap<u64, String>,
    query: Option<String>,
    check: Option<String>,
}
#[derive(Deserialize)]
struct Location {
    database: String,
    schema: String,
}
impl Location {
    fn path(&self) -> String {
        format!("{}.{}", self.database, self.schema)
    }
}
#[derive(Deserialize)]
struct Layout {
    input: Location,
    models: Location,
    tech: Location,
    slot: String,
}
#[derive(Deserialize)]
struct Entry {
    generation: String,
    layout: Layout,
    bindings: Vec<Mapping>,
}

pub(crate) struct Routes {
    slot: String,
    models: String,
    tech: String,
    input: String,
    entries: BTreeMap<String, Mapping>, // keyed by the logical table within MODELS
    pinned: BTreeMap<String, String>,
    checks: BTreeMap<String, String>,
}

fn trim(sql: &str) -> &str {
    sql.trim().trim_end_matches(';')
}
pub(crate) fn binding_key(b: &typeql_protocol::read_manifest::ReadBinding) -> String {
    let mut b = b.clone();
    b.physical = b.address.clone();
    fingerprint(&b)
}
impl Routes {
    fn file(id: &str) -> Result<Entry> {
        let file = std::env::var_os("TYPEQL_SNOWFLAKE_OWNER")
            .ok_or("server: missing TYPEQL_SNOWFLAKE_OWNER")?;
        if !Path::new(&file).is_absolute() {
            return Err("server: require absolute owner file".into());
        }
        Self::entry(&std::fs::read(file)?, id)
    }
    fn entry(bytes: &[u8], id: &str) -> Result<Entry> {
        #[derive(Deserialize)]
        struct Head<'a> {
            generation: String,
            #[serde(borrow)]
            layout: &'a serde_json::value::RawValue,
            #[serde(borrow)]
            bindings: &'a serde_json::value::RawValue,
        }
        let mut rows = serde_json::from_slice::<Vec<Head>>(bytes)?
            .into_iter()
            .filter(|e| e.generation == id);
        let one = rows.next().ok_or("server: missing owner slot")?;
        if rows.next().is_some() {
            return Err("ambiguous owner slot".into());
        }
        Ok(Entry {
            generation: one.generation,
            layout: serde_json::from_str(one.layout.get())?,
            bindings: serde_json::from_str(one.bindings.get())?,
        })
    }
    #[cfg(test)]
    pub(crate) fn from_bytes(bytes: &[u8], id: &str) -> Result<Self> {
        Self::new(Self::entry(bytes, id)?)
    }
    pub(super) fn load(id: &str, models: &str, input: &str, tech: &str) -> Result<Self> {
        let r = Self::new(Self::file(id)?)?;
        if r.models != models || r.tech != tech || r.input != input {
            return Err("server: mismatched inline owner layout".into());
        }
        Ok(r)
    }
    fn new(e: Entry) -> Result<Self> {
        let layout = e.layout;
        if !typeql_protocol::read_manifest::generation_id(&e.generation)
            || layout.input.path() == layout.tech.path()
            || layout.input.path() == layout.models.path()
            || layout.tech.path() == layout.models.path()
        {
            return Err("invalid or overlapping owner slots".into());
        }
        let mut r = Self {
            slot: e.generation,
            models: layout.models.path(),
            input: layout.input.path(),
            tech: layout.tech.path(),
            entries: BTreeMap::new(),
            pinned: BTreeMap::new(),
            checks: BTreeMap::new(),
        };
        if r.slot != layout.slot
            || [&r.models, &r.input, &r.tech]
                .iter()
                .any(|s| !typeql_protocol::read_manifest::qualified_schema(s))
        {
            return Err("invalid owner layout".into());
        }
        for m in e.bindings {
            let name = &m.writer.table;
            if !r.is_model(&m.writer) || m.reader.database != r.tech {
                return Err("wrong owner address".into());
            }
            if let Some(v) = &m.view {
                let p = &v.recipe;
                if p.definition.address != m.writer
                    || v.definition != fingerprint(&p.definition)
                    || v.query != p.query.as_ref().map(fingerprint)
                    || v.check != p.check.as_ref().map(fingerprint)
                    || v.formats
                        != p.formats
                            .iter()
                            .map(|(i, f)| (*i, fingerprint(f)))
                            .collect()
                    || m.reader.table != generation_table(&r.slot, name)?
                {
                    return Err("inconsistent inline proof".into());
                }
                p.validate(&r.input)?;
                if let Some(check) = &p.check {
                    let a = provision::check_address(&m.reader, &r.slot, &m.writer)?;
                    r.checks.insert(table(&a), trim(check).into());
                }
            } else if !super::inline::physical_name(&m.reader.table, name) {
                return Err("invalid physical source".into());
            }
            if r.pinned
                .insert(m.reader.table.clone(), name.clone())
                .is_some()
                || r.entries.insert(name.clone(), m).is_some()
            {
                return Err("duplicate inline binding".into());
            }
        }
        Ok(r)
    }
    fn is_model(&self, a: &Address) -> bool {
        if a.database == typeql_protocol::read_manifest::HISTORY_DOMAIN {
            let mut base = a.clone();
            if let Some(name) = a.table.strip_suffix("__typeql_batches") {
                base.table = name.into()
            }
            return typeql_protocol::read_manifest::stream_key(&base);
        }
        SchemaProfile::Snowflake.resolved_key(a, self.tech.split('.').next().unwrap())
            == format!("{}.{}", self.models, a.table)
    }
    pub(super) fn parts(&self) -> Result<String> {
        Ok(table(&Address {
            database: self.tech.clone(),
            table: generation_table(&self.slot, "_TQ_PARTS")?,
        }))
    }
    pub(super) fn check(&self, d: &Definition) -> Result<()> {
        if self
            .entries
            .get(&d.address.table)
            .and_then(|m| m.view.as_ref())
            .is_none_or(|v| v.recipe.definition != *d)
        {
            return Err("refresh: mismatched inline contract".into());
        }
        Ok(())
    }
    pub(super) fn confirm(&self, p: &mut Program, d: &Definition, cut: &Discovery) -> Result<()> {
        self.check(d)?;
        let source = lit(&d.input.as_ref().ok_or("missing history input")?.scan());
        let registry = cut.history.as_ref().ok_or("missing accepted parts")?;
        let mut parts = vec![];
        for b in &registry.batches {
            for part in &b.parts {
                parts.push(format!("({source},{},{})", b.batch_id, part.schema_version));
            }
        }
        for chunk in parts.chunks(1000) {
            p.dml(format!(
                "INSERT INTO {} (SOURCE,BATCH_ID,SCHEMA_VERSION) VALUES {}",
                self.parts()?,
                chunk.join(",")
            ));
            p.affected(chunk.len());
        }
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn guards(&self) -> Result<Vec<String>> {
        self.checks.keys().map(|k| self.guard(k)).collect()
    }
    pub(super) fn guard(&self, token: &str) -> Result<String> {
        let sql = self.checks.get(token).ok_or("missing reader contract")?;
        Ok(format!("({})", self.expand(sql)?))
    }
    pub(super) fn physical(&self, a: &Address) -> Result<Address> {
        if let Some(m) = self.entries.get(&a.table) {
            return Ok(m.reader.clone());
        }
        if let Some(base) = a
            .table
            .strip_suffix("_CHANGES")
            .and_then(|t| self.entries.get(t))
        {
            if base.view.is_none() {
                return Ok(Address {
                    database: self.tech.clone(),
                    table: format!("{}_CHANGES", base.reader.table),
                });
            }
        }
        Ok(Address {
            database: self.tech.clone(),
            table: generation_table(&self.slot, &a.table)?,
        })
    }
    pub(crate) fn expand<'a>(&self, sql: &'a str) -> Result<Cow<'a, str>> {
        self.expand_at(sql, &mut Vec::new(), &mut 4096)
    }
    fn expand_at<'a>(
        &self,
        sql: &'a str,
        stack: &mut Vec<String>,
        budget: &mut usize,
    ) -> Result<Cow<'a, str>> {
        let demand = Demand::parse(sql)?;
        placement::substitute(sql, |a| {
            let logical = self.is_model(a);
            let name = if logical {
                a.table.as_str()
            } else if a.database == self.tech {
                if let Some(n) = self.pinned.get(&a.table) {
                    n
                } else {
                    return Ok(None);
                }
            } else {
                let key =
                    SchemaProfile::Snowflake.resolved_key(a, self.tech.split('.').next().unwrap());
                if key != format!("{}.{}", self.input, a.table) {
                    return Err("relation outside pinned Snowflake locations".into());
                }
                return Ok(None);
            };
            let (base, batches) = if self.entries.contains_key(name) {
                (name, false)
            } else if let Some(n) = name.strip_suffix("__typeql_batches") {
                (n, true)
            } else {
                (name, false)
            };
            if a.database == typeql_protocol::read_manifest::HISTORY_DOMAIN
                && self
                    .entries
                    .get(base)
                    .is_none_or(|m| m.writer.database != a.database || m.view.is_none())
            {
                return Err("missing inline history".into());
            }
            let Some(v) = self.entries.get(base).and_then(|m| m.view.as_ref()) else {
                return Ok(logical
                    .then(|| self.physical(a).map(|p| table(&p)))
                    .transpose()?);
            };
            if stack.len() >= 64 || stack.iter().any(|n| n == base) || *budget == 0 {
                return Err("recursive or excessive inline plan".into());
            }
            *budget -= 1;
            stack.push(base.into());
            let recipe = &v.recipe;
            let body = if let Some(source) = &recipe.definition.input {
                self.history(recipe, source, batches, &demand)?
            } else {
                if batches {
                    return Err("formula has no history registry".into());
                }
                let query = narrow(
                    trim(recipe.query.as_deref().ok_or("missing projection")?),
                    &demand,
                )?;
                let body = self.expand_at(&query, stack, budget)?;
                let mut fields = Vec::new();
                for s in &recipe.definition.slots {
                    if demand.wants(&s.name) {
                        let q = quote(&s.name);
                        fields.push(format!("CAST({q} AS {}) AS {q}", ty(s)?));
                    }
                }
                if fields.is_empty() {
                    fields.push("1 AS __TQ_PRESENT".into())
                }
                format!("SELECT {} FROM ({body}) src", fields.join(", "))
            };
            stack.pop();
            Ok(Some(format!("({body})")))
        })
    }
    fn history(
        &self,
        p: &Recipe,
        source: &Address,
        batches: bool,
        demand: &Demand,
    ) -> Result<String> {
        let d = &p.definition;
        let generation = lit(&fingerprint(source));
        let family = lit(&source.scan());
        let headers = table(&Address {
            database: self.input.clone(),
            table: "BATCHES".into(),
        });
        let parts = self.parts()?;
        if batches {
            return Ok(format!(
                r#"SELECT CAST({generation} AS VARCHAR) AS GENERATION,b.BATCH_ID,b.PUBLISHED_AT,b.BREAKING,b."ROWS",b.CONTENT_HASH FROM {headers} b WHERE b.SOURCE={family} AND EXISTS (SELECT 1 FROM {parts} p WHERE p.SOURCE=b.SOURCE AND p.BATCH_ID=b.BATCH_ID)"#
            ));
        }
        let h = d.history.as_ref().ok_or("missing history contract")?;
        let mut union = Vec::new();
        for (id, schema) in &p.formats {
            let version = if schema.version == 0 {
                "NULL".into()
            } else {
                schema.version.to_string()
            };
            let fields = h.project_fields(
                &d.slots,
                schema,
                &generation,
                r#"r."_batch_id""#,
                &version,
                |k| format!("r.{}", quote(k)),
            )?;
            let mut selected = vec![];
            for (s, value) in d.slots.iter().zip(fields) {
                if demand.wants(&s.name) {
                    selected.push(format!("CAST({value} AS {}) AS {}", ty(s)?, quote(&s.name)))
                }
            }
            if demand.wants("UPDATED_AT") {
                selected.push("b.PUBLISHED_AT AS UPDATED_AT".into())
            }
            if selected.is_empty() {
                selected.push("1 AS __TQ_PRESENT".into())
            }
            union.push(format!(r#"SELECT {} FROM {} r JOIN {parts} p ON p.SOURCE={family} AND p.SCHEMA_VERSION={id} AND r."_batch_id"=p.BATCH_ID JOIN {headers} b ON b.SOURCE=p.SOURCE AND b.BATCH_ID=p.BATCH_ID"#,selected.join(", "),table(&schema.address)));
        }
        Ok(union.join(" UNION ALL "))
    }
}

pub(crate) fn physical_name(physical: &str, name: &str) -> bool {
    physical
        .strip_prefix("TQ_")
        .and_then(|s| s.split_once("__"))
        .is_some_and(|(id, tail)| tail == name && typeql_protocol::read_manifest::generation_id(id))
}

pub(crate) fn cli_sql(
    sql: &str,
    bindings: impl FnOnce() -> std::result::Result<
        Vec<typeql_protocol::read_manifest::ReadBinding>,
        String,
    >,
) -> std::result::Result<String, String> {
    let Some(slot) = std::env::var_os("TYPEQL_SNOWFLAKE_SLOT") else {
        if sql.contains(&quote(typeql_protocol::read_manifest::HISTORY_DOMAIN)) {
            return Err(
                "SQL for a managed input requires TYPEQL_SNOWFLAKE_SLOT and TYPEQL_SNOWFLAKE_OWNER"
                    .into(),
            );
        }
        return Ok(sql.into());
    };
    let slot = slot.to_str().ok_or("invalid Snowflake slot")?;
    let routes = Routes::file(slot)
        .and_then(Routes::new)
        .map_err(|e| e.to_string())?;
    // CLI compilation uses the local model. Never redirect a logical key
    // to an older or unrelated slot just because its input name matches.
    for b in bindings()?.iter().filter(|b| b.managed) {
        let m = routes
            .entries
            .get(&b.address.table)
            .ok_or("missing managed binding")?;
        if m.writer != b.address || m.binding.as_ref() != Some(&binding_key(b)) {
            return Err("local reader differs from the selected slot".into());
        }
    }
    routes
        .expand(sql)
        .map(Cow::into_owned)
        .map_err(|e| e.to_string())
}

pub(crate) fn read_sql(manifest: &ReadManifest, sql: &str) -> std::result::Result<String, String> {
    if std::env::var_os("TYPEQL_SNOWFLAKE_OWNER").is_none() {
        if manifest
            .bindings
            .iter()
            .any(|b| typeql_protocol::read_manifest::stream_key(&b.address))
        {
            return Err("missing pinned Snowflake input routes".into());
        }
        return Ok(sql.into());
    }
    let run = || -> Result<String> {
        let routes = Routes::new(Routes::file(&manifest.release)?)?;
        for b in manifest.bindings.iter().filter(|b| b.managed) {
            let m = routes
                .entries
                .get(&b.address.table)
                .ok_or("missing pinned projection")?;
            if m.writer != b.address
                || m.reader != b.physical
                || m.binding.as_ref() != Some(&binding_key(b))
            {
                return Err("reader manifest differs from inline routes".into());
            }
        }
        Ok(routes.expand(sql)?.into_owned())
    };
    run().map_err(|e| format!("Snowflake read plan: {e}"))
}

// The printer quotes every physical identifier. Count identifiers from all
// clauses, including predicates, joins and windows. A wildcard or a spelling
// we cannot prove safe keeps the wider projection.
struct Demand {
    names: BTreeSet<String>,
    all: bool,
}
impl Demand {
    fn parse(sql: &str) -> Result<Self> {
        let mut d = Self {
            names: BTreeSet::new(),
            all: false,
        };
        let mut previous = "";
        tokens(sql, |_, _, word| {
            if word.starts_with('"') {
                d.names
                    .insert(word[1..word.len() - 1].replace("\"\"", "\""));
            } else if word == "*" {
                // A wildcard needs every input. Multiplication and COUNT(*)
                // depend on their operands or row count, respectively.
                d.all |= matches!(previous, "." | "," | "SELECT" | "ALL" | "DISTINCT" | "");
            } else if word.as_bytes()[0].is_ascii_alphabetic() || word.starts_with('_') {
                d.names.insert(word.to_ascii_uppercase());
            }
            previous = word;
        })?;
        Ok(d)
    }
    fn wants(&self, k: &str) -> bool {
        self.all || self.names.contains(k)
    }
}
fn tokens<'a>(sql: &'a str, mut visit: impl FnMut(usize, usize, &'a str)) -> Result<()> {
    let b = sql.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < b.len() {
        let start = i;
        match b[i] {
            b'\'' => {
                i = placement::end(b, i)?;
                continue;
            }
            b'"' => i = placement::end(b, i)?,
            c if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            c if c.is_ascii_alphanumeric() || c == b'_' => {
                i += 1;
                while b
                    .get(i)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                {
                    i += 1
                }
            }
            _ => i += sql[i..].chars().next().unwrap().len_utf8(),
        }
        let word = &sql[start..i];
        if word == ")" {
            depth = depth.saturating_sub(1)
        }
        visit(start, depth, word);
        if word == "(" {
            depth += 1
        }
    }
    Ok(())
}

// The only projection lists we trim are the printer's named scalar columns.
// Never reconstruct predicates, infer a filter for a history branch or move
// a predicate through a latest-state selection. Preserve the original bytes
// of expressions, parameters and literals.
fn narrow(sql: &str, demand: &Demand) -> Result<String> {
    if demand.all {
        return Ok(sql.into());
    }
    let mut ts = vec![];
    tokens(sql, |pos, depth, w| ts.push((pos, depth, w)))?;
    if ts.iter().any(|(_, _, w)| {
        matches!(
            *w,
            "UNION" | "EXCEPT" | "INTERSECT" | "RECURSIVE" | "DISTINCT" | "PIVOT" | "UNPIVOT"
        )
    }) || ts
        .windows(3)
        .any(|s| s[0].2 == "ORDER" && s[1].2 == "BY" && s[2].2.as_bytes()[0].is_ascii_digit())
    {
        return Ok(sql.into());
    }
    let mut out = sql.to_owned();
    for (i, &(start, depth, w)) in ts.iter().enumerate().rev() {
        if w != "SELECT"
            || depth > 1
            || (depth == 1
                && !(i >= 3
                    && ts[i - 1].2 == "("
                    && ts[i - 2].2 == "AS"
                    && ts[i - 3].2.starts_with('"')))
        {
            continue;
        }
        // Grouping is a barrier for its own SELECT. A sibling CTE that
        // finds the latest revision must not force every payload field
        // into the ungrouped history projection and final SELECT.
        let mut scope = ts[i + 1..]
            .iter()
            .take_while(|(_, level, _)| *level >= depth);
        if scope.any(|(_, level, word)| {
            (*level == depth && matches!(*word, "GROUP" | "HAVING"))
                || matches!(
                    *word,
                    "COUNT" | "MAX" | "MIN" | "SUM" | "AVG" | "LISTAGG" | "ANY_VALUE"
                )
        }) {
            continue;
        }
        let mut fields = Vec::new();
        let mut from = None;
        let mut field = start + 6;
        let mut last = "";
        let mut prior = "";
        let mut simple = true;
        for &(pos, level, token) in &ts[i + 1..] {
            if level < depth {
                break;
            }
            if level != depth {
                continue;
            }
            if matches!(token, "DISTINCT" | "TOP" | "*") {
                simple = false;
                break;
            }
            if matches!(token, "," | "FROM") {
                if !last.starts_with('"') || !matches!(prior, "AS" | ".") {
                    simple = false;
                    break;
                }
                fields.push((field, pos, last[1..last.len() - 1].replace("\"\"", "\"")));
                if token == "FROM" {
                    from = Some(pos);
                    break;
                }
                field = pos + 1;
            }
            prior = last;
            last = token;
        }
        let Some(end) = from.filter(|_| simple) else {
            continue;
        };
        let suffix = Demand::parse(&out[end..])?;
        let kept: Vec<_> = fields
            .iter()
            .filter(|(_, _, name)| suffix.wants(name) || (depth == 0 && demand.wants(name)))
            .map(|(a, b, _)| sql[*a..*b].trim())
            .collect();
        if !kept.is_empty() && kept.len() != fields.len() {
            out.replace_range(start + 6..end, &format!(" {} ", kept.join(", ")));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cardinality_and_predicates_survive_projection_trimming() {
        let demand = Demand::parse(r#"SELECT "score" * 2,COUNT(*) FROM T WHERE "y"='*'"#).unwrap();
        assert!(
            !demand.all && demand.wants("score") && demand.wants("y") && !demand.wants("unused")
        );
        assert!(Demand::parse(r#"SELECT "t".* FROM T AS "t""#).unwrap().all);
        for sql in [
            r#"SELECT DISTINCT a AS "score", b AS "hidden" FROM T"#,
            r#"SELECT a AS "score", b AS "hidden" FROM T ORDER BY 2"#,
            r#"SELECT a AS "score", b AS "hidden" FROM T GROUP BY 1,2"#,
            r#"SELECT a AS "score", b AS "hidden" FROM T UNION ALL SELECT x, y FROM U"#,
        ] {
            assert_eq!(narrow(sql, &demand).unwrap(), sql);
        }
    }
    #[test]
    fn latest_grouping_does_not_keep_an_unused_payload_in_another_cte() {
        let sql = r#"WITH "s" AS (SELECT "r"."id","r"."payload","r"."rev" FROM "R" AS "r"), "latest" AS (SELECT "s"."id", MAX("s"."rev") AS "last" FROM "s" GROUP BY "s"."id") SELECT "s"."id" AS "k","s"."payload" FROM "s" JOIN "latest" ON "s"."id"="latest"."id" AND "s"."rev"="latest"."last""#;
        let cut = narrow(sql, &Demand::parse(r#"SELECT "k" FROM "C""#).unwrap()).unwrap();
        assert!(
            !cut.contains("payload")
                && cut.contains(r#"MAX("s"."rev") AS "last""#)
                && cut.contains(r#""r"."rev""#)
                && cut.contains("GROUP BY"),
            "{cut}"
        );
    }
    #[test]
    fn only_trim_named_projections_and_preserve_window_inputs() {
        let sql = r#"WITH "s" AS (SELECT "r"."id","r"."v","r"."hidden","r"."revision" FROM "A"."S"."T" AS "r") SELECT "s"."id" AS "i", "s"."v" AS "v","s"."hidden" AS "unused" FROM "s" WHERE "s"."revision" > 0"#;
        let cut = narrow(
            sql,
            &Demand::parse(r#"SELECT "q"."i" FROM "B"."OUT"."Q" AS "q" WHERE "q"."v"=0"#).unwrap(),
        )
        .unwrap();
        assert!(
            !cut.contains("hidden") && cut.contains("revision") && cut.contains("\"v\""),
            "{cut}"
        );
        assert_eq!(
            narrow(sql, &Demand::parse("SELECT * FROM q").unwrap()).unwrap(),
            sql
        );
    }
}
