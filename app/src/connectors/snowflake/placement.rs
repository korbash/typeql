//! Physical bindings for generated Snowflake statements. The server keeps
//! logical paths in receipts, checksums and plans. Only a relation operand
//! (never an alias, column or quoted payload) selects a physical table.
#[cfg(test)]
mod tests;
use super::{table, Address, Db, Result, SchemaProfile};
use std::borrow::Cow;
use typeql_protocol::read_manifest::{generation_id, generation_table};

impl Db {
    pub(super) fn named_slot(&self) -> Option<(&str, &str)> {
        self.runs_schema()?.rsplit_once('.')
    }

    pub(super) fn check_slot(&self, key: &str) -> Result<()> {
        let (models, id) = key
            .rsplit_once('.')
            .ok_or("server: expected a named writer slot")?;
        let tech = format!("{}.{}", self.database, self.schema);
        if !self.trusted
            || !generation_id(id)
            || models == tech
            || models == self.registry.database
            || self.registry.database == tech
            || [models, &self.registry.database, &tech]
                .iter()
                .any(|path| !typeql_protocol::read_manifest::qualified_schema(path))
        {
            return Err("server: invalid named writer slot".into());
        }
        Ok(())
    }

    pub(super) fn physical(&self, a: &Address) -> Result<Address> {
        let Some((models, id)) = self.named_slot() else {
            return Ok(a.clone());
        };
        let key = SchemaProfile::Snowflake.resolved_key(a, &self.database);
        if key == format!("{models}.{}", a.table) || typeql_protocol::read_manifest::stream_key(a) {
            if let Some(routes) = &self.inline {
                return Ok(routes.physical(a)?);
            }
            return Ok(Address {
                database: format!("{}.{}", self.database, self.schema),
                table: generation_table(id, &a.table)?,
            });
        }
        let tech = format!("{}.{}", self.database, self.schema);
        if key != format!("{}.{}", self.registry.database, a.table)
            && key != format!("{tech}.{}", a.table)
        {
            return Err("server: relation outside the authorized Snowflake locations".into());
        }
        Ok(a.clone())
    }

    pub(super) fn routed<'a>(&self, sql: &'a str) -> Result<Cow<'a, str>> {
        if self.named_slot().is_none() {
            return Ok(Cow::Borrowed(sql));
        }
        if let Some(routes) = &self.inline {
            return routes.expand(sql);
        }
        route(sql, |a| self.physical(a))
    }
}

pub(super) fn route<'a>(
    sql: &'a str,
    physical: impl Fn(&Address) -> Result<Address>,
) -> Result<Cow<'a, str>> {
    substitute(sql, |a| {
        let mapped = physical(a)?;
        Ok((mapped != *a).then(|| table(&mapped)))
    })
}

pub(super) fn append(out: &mut String, text: &str) -> Result<()> {
    let limit = typeql_protocol::protocol::MAX_MESSAGE_BYTES;
    if out.len().saturating_add(text.len()) > limit {
        return Err(format!("TypeQL SQL output exceeds the {limit} byte message limit").into());
    }
    out.push_str(text);
    Ok(())
}

pub(super) fn substitute<'a>(
    sql: &'a str,
    mut physical: impl FnMut(&Address) -> Result<Option<String>>,
) -> Result<Cow<'a, str>> {
    let b = sql.as_bytes();
    let mut i = 0;
    let mut last = 0;
    let mut out = String::new();
    let mut relation = false;
    let mut distinct = false;
    let mut table_ddl = false;
    while i < b.len() {
        let start = i;
        match b[i] {
            c if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'\'' => i = end(b, i)?,
            b'"' => {
                i = end(b, i)?;
                if relation {
                    let mut parts = vec![&sql[start + 1..i - 1]];
                    while b.get(i..i + 2) == Some(b".\"") {
                        let j = i + 1;
                        i = end(b, j)?;
                        parts.push(&sql[j + 1..i - 1]);
                    }
                    if parts.len() >= 2 {
                        let name = parts.pop().unwrap().replace("\"\"", "\"");
                        let address = Address {
                            database: parts.join(".").replace("\"\"", "\""),
                            table: name,
                        };
                        if let Some(mapped) = physical(&address)? {
                            append(&mut out, &sql[last..start])?;
                            append(&mut out, &mapped)?;
                            last = i;
                        }
                    }
                }
            }
            c if c.is_ascii_alphanumeric() || c == b'_' => {
                i += 1;
                while b
                    .get(i)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                {
                    i += 1;
                }
                let word = sql[start..i].to_ascii_uppercase();
                relation = match word.as_str() {
                    "FROM" => !distinct,
                    "LIKE" => table_ddl,
                    "JOIN" | "INTO" | "UPDATE" | "TABLE" | "USING" => true,
                    _ => false,
                };
                distinct = word == "DISTINCT";
                table_ddl = word == "TABLE";
                continue;
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                return Err("refresh: unexpected SQL comment".into())
            }
            b'/' if matches!(b.get(i + 1), Some(b'/' | b'*')) => {
                return Err("refresh: unexpected SQL comment".into())
            }
            b'$' if b.get(i + 1) == Some(&b'$') => {
                return Err("refresh: unexpected SQL delimiter".into())
            }
            _ => i += 1,
        }
        if !(table_ddl && relation && b[start] == b'"') {
            table_ddl = false;
        }
        relation = false;
        distinct = false;
    }
    if last == 0 {
        return Ok(Cow::Borrowed(sql));
    }
    append(&mut out, &sql[last..])?;
    Ok(Cow::Owned(out))
}

pub(super) fn end(b: &[u8], start: usize) -> Result<usize> {
    let delimiter = b[start];
    let mut i = start + 1;
    while i < b.len() {
        let c = b[i];
        i += 1;
        if c == delimiter {
            if b.get(i) != Some(&delimiter) {
                return Ok(i);
            }
            i += 1;
        } else if c == b'\\' && delimiter == b'\'' {
            i += 1;
        }
    }
    Err("refresh: unterminated SQL token".into())
}
