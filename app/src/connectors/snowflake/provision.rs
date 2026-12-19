//! Pure owner-side SQL. No credentials, execution path or schema discovery.
use super::{derived, inputs, lit, quote, registry, table};
mod views;
use serde::Serialize;
use std::collections::BTreeMap;
use typeql_protocol::refresh::{Address, Definition, SchemaColumn};
pub(crate) use views::{check_address, Catalog};

type Columns = BTreeMap<String, SchemaColumn>;
type Result<T> = std::result::Result<T, String>;

#[derive(Serialize)]
pub(crate) struct Object {
    pub kind: &'static str,
    pub target: Option<String>,
    pub address: Address,
    pub columns: Columns,
    pub ddl: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
}

fn create(
    kind: &'static str,
    target: Option<&str>,
    address: Address,
    columns: Columns,
) -> Result<Object> {
    if columns
        .keys()
        .any(|name| name.is_empty() || name.chars().count() > 255 || name.contains('\0'))
    {
        return Err(format!("invalid physical column in {}", address.scan()));
    }
    let ddl = format!(
        "CREATE TABLE {} ({})",
        table(&address),
        derived::column_list(&columns)
    );
    Ok(Object {
        kind,
        target: target.map(str::to_owned),
        address,
        columns,
        ddl,
        seed: None,
    })
}

fn fixed(path: &str, name: &str, kind: &'static str, fields: &[(&str, &str)]) -> Result<Object> {
    let columns = fields
        .iter()
        .map(|(key, ty)| {
            (
                key.to_string(),
                SchemaColumn {
                    ty: ty.to_string(),
                    nullable: kind == "input_registry",
                },
            )
        })
        .collect();
    create(
        kind,
        None,
        Address {
            database: path.into(),
            table: name.into(),
        },
        columns,
    )
}

const NUMBER: &str = "NUMBER(38,0)";
const TEXT: &str = "VARCHAR";

pub(crate) fn registries(input: &str) -> Result<Vec<Object>> {
    registry::REGISTRIES
        .iter()
        .map(|(name, fields)| fixed(input, name, "input_registry", fields))
        .collect()
}

pub(crate) fn control(tech: &str, queue: bool) -> Result<Vec<Object>> {
    let mut objects = Vec::new();
    let mut add = |name: &str, fields: &[(&str, &str)]| -> Result<()> {
        let mut object = fixed(tech, name, "control", fields)?;
        if matches!(name, "_TQ_FENCE" | "_TQ_PUBLISH_LOCK") {
            object.seed = Some(format!(
                "INSERT INTO {} (REV) VALUES (0)",
                table(&object.address)
            ));
        }
        objects.push(object);
        Ok(())
    };
    add("_TQ_SERVER", &[("OWNER_ID", TEXT), ("BODY", TEXT)])?;
    add("_TQ_FENCE", &[("REV", NUMBER)])?;
    add(
        "_TQ_BATCH_LOG",
        &[("SOURCE", TEXT), ("BATCH_ID", NUMBER), ("BODY", TEXT)],
    )?;
    add("_TQ_OFFERS", &[("ID", TEXT), ("STAMP_MS", NUMBER)])?;
    add(
        "_TQ_CHECKS",
        &[
            ("OWNER_ID", "VARCHAR(64)"),
            ("RUN_ID", TEXT),
            ("BODY", TEXT),
        ],
    )?;
    add("_TQ_APPROVALS", &[("ID", TEXT)])?;
    add("TQ_SERVER_ACTIVE", &[("RELEASE", TEXT)])?;
    add(
        "TQ_SERVER_RELEASES",
        &[
            ("RELEASE", TEXT),
            ("MANIFEST", TEXT),
            ("SCOPE", TEXT),
            ("ROUTE", TEXT),
            ("PROFILE", TEXT),
        ],
    )?;
    if queue {
        add(
            "_TQ_PUBLISH_REQUESTS",
            &[
                ("OWNER_ID", "VARCHAR(64)"),
                ("REQUEST_ID", "VARCHAR(32)"),
                ("REQUEST_KEY", "VARCHAR(64)"),
                ("STATE", "VARCHAR(9)"),
                ("BODY", TEXT),
            ],
        )?;
        add("_TQ_PUBLISH_LOCK", &[("REV", NUMBER)])?;
    }
    Ok(objects)
}

pub(crate) fn archive(tech: &str, name: &str) -> Result<Object> {
    fixed(
        tech,
        name,
        "archive",
        &[
            ("RUN_SEQ", NUMBER),
            ("TARGET", TEXT),
            ("ADDRESS", TEXT),
            ("GENERATION", TEXT),
            ("VERSION", NUMBER),
            ("PLAN_ID", TEXT),
            ("PLAN", TEXT),
            ("RECEIPT", TEXT),
            ("WRITTEN", "BOOLEAN"),
            ("STATE_HASH", TEXT),
        ],
    )
}

pub(crate) fn relations(d: &Definition) -> Result<Vec<Object>> {
    inputs::layouts(d)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|(address, columns)| {
            let kind = if address == d.address {
                "target"
            } else if address == d.address.batches() {
                "history_registry"
            } else {
                "changes"
            };
            create(kind, Some(&d.target), address, columns)
        })
        .collect()
}

impl Object {
    pub fn physical(&self, tech: &str, name: String) -> Result<Self> {
        create(
            self.kind,
            self.target.as_deref(),
            Address {
                database: tech.into(),
                table: name,
            },
            self.columns.clone(),
        )
    }
    pub fn view(&self, models: &str, tech: &str, branches: &[(String, Address)]) -> Self {
        let address = Address {
            database: models.into(),
            table: self.address.table.clone(),
        };
        let pointer = table(&Address {
            database: tech.into(),
            table: "TQ_SERVER_ACTIVE".into(),
        });
        let fields = self
            .columns
            .keys()
            .map(|k| quote(k))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = branches
            .iter()
            .map(|(slot, source)| {
                format!(
            "SELECT {fields} FROM {} WHERE EXISTS (SELECT 1 FROM {pointer} WHERE RELEASE={})",
            table(source),lit(slot)
        )
            })
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        let ddl = format!("CREATE VIEW {} AS {sql}", table(&address));
        Object {
            kind: self.kind,
            target: self.target.clone(),
            address,
            columns: self.columns.clone(),
            ddl,
            seed: None,
        }
    }
}
