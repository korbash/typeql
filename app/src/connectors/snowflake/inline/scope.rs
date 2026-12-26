//! Snowflake can resolve a shadowing WITH name as a recursive reference.
//! Each printed plan has unique names in isolation. Reconcile them after
//! binding so the saved SQL, proofs and typed operand offsets stay intact.
use super::{placement::append, quote, tokens, BTreeMap, BTreeSet, Result};

struct Scope<'a> {
    depth: usize,
    declaring: bool,
    names: BTreeSet<String>,
    renamed: BTreeMap<&'a str, usize>,
}

#[derive(Default)]
struct Names {
    reserved: BTreeSet<String>,
    bases: Vec<String>,
}

impl Names {
    // Only numeric suffixes can collide with a generated name. Include
    // later declarations and relation operands, even in unrelated scopes.
    fn reserve(&mut self, word: &str) {
        let quoted = word.starts_with('"');
        let name = if quoted {
            &word[1..word.len() - 1]
        } else {
            word
        };
        if name
            .rsplit_once('_')
            .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            self.reserved
                .insert(name.replace("\"\"", "\"").to_lowercase());
        }
    }

    fn allocate(mut self) -> Vec<String> {
        let mut suffix = BTreeMap::new();
        let mut names = Vec::new();
        for base in self.bases {
            // Leave room for the suffix within the identifier limit.
            let stem: String = base.chars().take(240).collect();
            let n = suffix.entry(stem.to_lowercase()).or_insert(1);
            loop {
                *n += 1;
                let name = format!("{stem}_{n}");
                if self.reserved.insert(name.to_lowercase()) {
                    names.push(quote(&name));
                    break;
                }
            }
        }
        names
    }
}

/// The printer uses quoted CTEs and FROM/JOIN "name" [AS "alias"].
/// Resolve only those relation operands, leaving column qualifiers intact.
pub(super) fn isolate(sql: String) -> Result<String> {
    if sql.matches("WITH").nth(1).is_none() {
        return Ok(sql);
    }
    let mut scopes = Vec::<Scope>::new();
    let mut selects = Vec::new();
    let mut names = Names::default();
    let mut edits = Vec::new();
    let mut prev = "";
    let mut prev_end = 0;
    let mut relation = false;
    tokens(&sql, |pos, depth, word| {
        names.reserve(word);
        match word {
            ";" => {
                scopes.clear();
                selects.clear();
            }
            ")" => {
                while scopes.last().is_some_and(|s| s.depth > depth) {
                    scopes.pop();
                }
                while selects.last().is_some_and(|&d| d > depth) {
                    selects.pop();
                }
            }
            "WITH" => scopes.push(Scope {
                depth,
                declaring: true,
                names: BTreeSet::new(),
                renamed: BTreeMap::new(),
            }),
            "SELECT" => {
                if selects.last() != Some(&depth) {
                    selects.push(depth);
                }
                if let Some(s) = scopes.last_mut().filter(|s| s.depth == depth) {
                    s.declaring = false;
                }
            }
            _ if word.starts_with('"') && !scopes.is_empty() => {
                let (scope, outer) = scopes.split_last_mut().unwrap();
                if scope.declaring && scope.depth == depth && matches!(prev, "WITH" | ",") {
                    let name = word[1..word.len() - 1].replace("\"\"", "\"");
                    let key = name.to_lowercase();
                    if outer.iter().any(|s| s.names.contains(&key)) {
                        let id = names.bases.len();
                        names.bases.push(name);
                        edits.push((pos, word, id, false));
                        scope.renamed.insert(word, id);
                    }
                    scope.names.insert(key);
                } else if relation {
                    let tail = sql[pos + word.len()..].trim_start();
                    if !tail.starts_with('.') {
                        if let Some(&id) = scopes.iter().rev().find_map(|s| s.renamed.get(word)) {
                            // Make the old implicit qualifier explicit.
                            let implicit = !tail.starts_with('"')
                                && tail.split_whitespace().next() != Some("AS");
                            edits.push((pos, word, id, implicit));
                        }
                    }
                }
            }
            _ => {}
        }
        // Exclude EXTRACT(... FROM ...) and IS [NOT] DISTINCT FROM.
        // The tokenizer skips literals, including in SELECT DISTINCT 'x'.
        relation = selects.last() == Some(&depth)
            && (word == "JOIN"
                || word == "FROM" && !(prev == "DISTINCT" && sql[prev_end..pos].trim().is_empty()));
        prev_end = pos + word.len();
        prev = word;
    })?;
    if edits.is_empty() {
        return Ok(sql);
    }
    let names = names.allocate();
    let mut out = String::new();
    let mut cursor = 0;
    for (pos, word, id, implicit) in edits {
        append(&mut out, &sql[cursor..pos])?;
        append(&mut out, &names[id])?;
        if implicit {
            append(&mut out, " AS ")?;
            append(&mut out, word)?;
        }
        cursor = pos + word.len();
    }
    append(&mut out, &sql[cursor..])?;
    Ok(out)
}
