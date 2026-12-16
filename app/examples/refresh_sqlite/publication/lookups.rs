//! Managed indexes are created by refresh under the target writer lock,
//! never by a supplier POST. Hints contain hashes and slot ordinals. Every identifier
//! in DDL comes from the executor's own validated history definition.
use super::*;

pub(in super::super) fn record(
    tx: &Transaction,
    settings: &Settings,
    installation: &str,
    plan: &RefreshPlan,
    lookups: &BTreeMap<Address, Vec<Vec<String>>>,
) -> Result<()> {
    let schema = quote(&settings.registry.database);
    tx.execute(
        &format!(
            "CREATE TABLE IF NOT EXISTS {schema}._tq_lookups(selector TEXT PRIMARY KEY) STRICT"
        ),
        [],
    )?;
    let mut add = tx.prepare(&format!(
        "INSERT INTO {schema}._tq_lookups VALUES(?) ON CONFLICT DO NOTHING"
    ))?;
    for d in std::iter::once(&plan.definition).chain(&plan.check_definitions) {
        let Some(keys) = lookups.get(&d.address).filter(|_| d.history.is_some()) else {
            continue;
        };
        let identity = fingerprint(&(installation, &settings.scope, d));
        for fields in keys {
            if fields.is_empty() || d.key.starts_with(fields) {
                continue;
            }
            if let [field] = fields.as_slice() {
                if d.slots.iter().any(|slot| &slot.name == field) {
                    add.execute([fingerprint(&(&identity, field))])?;
                }
                continue;
            }
            // Never store supplier-provided SQL or identifiers. The complete
            // definition fixes both the meaning and order of these ordinals.
            let mut selected = Vec::new();
            for field in fields {
                let index = d
                    .slots
                    .iter()
                    .position(|s| &s.name == field)
                    .ok_or("missing history lookup field")?;
                if !selected.contains(&index) {
                    selected.push(index);
                }
            }
            add.execute([format!("{identity}:{}", serde_json::to_string(&selected)?)])?;
        }
    }
    Ok(())
}

pub(in super::super) fn prepare(
    tx: &Transaction,
    settings: &Settings,
    d: &Definition,
) -> Result<()> {
    if d.history.is_none() || !storage::exists(tx, &settings.registry.database, "_tq_lookups")? {
        return Ok(());
    }
    let database = quote(&d.address.database);
    let installation: String = tx.query_row(
        &format!("SELECT installation FROM {database}._tq_server_generation WHERE singleton=1"),
        [],
        |row| row.get(0),
    )?;
    let identity = fingerprint(&(installation, &settings.scope, d));
    let mut selected = tx.prepare(&format!(
        "SELECT EXISTS(SELECT 1 FROM {}._tq_lookups WHERE selector=?)",
        quote(&settings.registry.database)
    ))?;
    let mut keys = BTreeSet::new();
    for (index, slot) in d.slots.iter().enumerate() {
        let selector = fingerprint(&(&identity, &slot.name));
        if selected.query_row([selector], |row| row.get::<_, bool>(0))? {
            keys.insert(vec![index]);
        }
    }
    let prefix = format!("{identity}:");
    let mut composites = tx.prepare(&format!(
        "SELECT selector FROM {}._tq_lookups WHERE selector>=? AND selector<?",
        quote(&settings.registry.database)
    ))?;
    let mut rows = composites.query([prefix.as_str(), &format!("{identity};")])?;
    while let Some(row) = rows.next()? {
        let selector = row.get_ref(0)?.as_str()?;
        let encoded = selector
            .strip_prefix(&prefix)
            .ok_or("invalid lookup identity")?;
        if encoded.len() > d.slots.len() * 22 + 2 {
            return Err("invalid lookup selector".into());
        }
        let indices: Vec<usize> = serde_json::from_str(encoded)?;
        if indices.is_empty()
            || indices.len() > d.slots.len()
            || indices.iter().any(|&i| i >= d.slots.len())
            || indices.iter().collect::<BTreeSet<_>>().len() != indices.len()
        {
            return Err("invalid lookup ordinals".into());
        }
        keys.insert(indices);
    }
    for key in keys {
        let columns = key.iter().map(|&i| &d.slots[i].name).collect::<Vec<_>>();
        let name = match columns.as_slice() {
            [field] => fingerprint(&(&d.address, field)),
            _ => fingerprint(&(&d.address, &columns)),
        };
        let fields = columns
            .iter()
            .map(|field| quote(field))
            .collect::<Vec<_>>()
            .join(",");
        tx.execute(
            &format!(
                "CREATE INDEX IF NOT EXISTS {database}._tq_reference_{name} ON {} ({fields})",
                quote(&d.address.table),
            ),
            [],
        )?;
    }
    Ok(())
}
