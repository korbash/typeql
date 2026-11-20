//! Convert a cube's SQL transport columns into exact, role-sensitive row IDs.
use super::{ApiError, ApiResult};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn decode(mut result: Value, cube: &Value) -> ApiResult<Value> {
    if cube.is_null() {
        return Ok(result);
    }
    let invalid = || ApiError::new(502, "Snowflake вернул некорректные ключи строк куба");
    let schema = cube["schema"].as_str().ok_or_else(invalid)?;
    let columns = result["columns"].as_array().ok_or_else(invalid)?;
    let width = columns.len();
    let find = |name: &Value| {
        columns
            .iter()
            .position(|column| column["name"] == *name)
            .ok_or_else(invalid)
    };
    let metadata = cube["axes"].as_array().ok_or_else(invalid)?;
    let axes = metadata
        .iter()
        .map(|axis| {
            let role = axis["role"].as_str().ok_or_else(invalid)?;
            let key = find(&axis["key"])?;
            let flag = axis
                .get("grouping")
                .filter(|name| !name.is_null())
                .map(find)
                .transpose()?;
            Ok((role, (key, flag)))
        })
        .collect::<ApiResult<BTreeMap<_, _>>>()?;
    if axes.len() != metadata.len() {
        return Err(invalid());
    }
    let hidden = axes
        .values()
        .flat_map(|(key, flag)| [Some(*key), *flag].into_iter().flatten())
        .collect::<BTreeSet<_>>();
    let visible = |cells: &[Value]| {
        cells
            .iter()
            .enumerate()
            .filter(|(index, _)| !hidden.contains(index))
            .map(|(_, value)| value.clone())
            .collect::<Vec<_>>()
    };
    let columns = visible(columns);
    let mut identities = Vec::new();
    let mut rows = Vec::new();
    for row in result["rows"].as_array().ok_or_else(invalid)? {
        let row = row
            .as_array()
            .filter(|row| row.len() == width)
            .ok_or_else(invalid)?;
        let mut facts = Vec::new();
        for (role, (key, flag)) in &axes {
            if let Some(flag) = flag {
                match row
                    .get(*flag)
                    .and_then(|value| value.as_f64().or_else(|| value.as_str()?.parse().ok()))
                {
                    Some(1.0) => continue,
                    Some(0.0) => {}
                    _ => return Err(invalid()),
                }
            }
            // The transport holds Snowflake's JSON spelling. Parsing it as a
            // number here could round a decimal and merge two different facts.
            let key = row
                .get(*key)
                .and_then(Value::as_str)
                .filter(|key| *key != "null")
                .ok_or_else(invalid)?;
            facts.push((*role, key));
        }
        identities.push(json!([schema, facts]).to_string());
        rows.push(visible(row));
    }
    result["columns"] = json!(columns);
    result["rows"] = json!(rows);
    result["rowIdentities"] = json!(identities);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_present_axes_before_discarding_transport_columns() {
        let columns = json!([{"name":"__typeql_axis_2"},{"name":"total"},
            {"name":"__typeql_grouping_1"},{"name":"__typeql_axis_1"},{"name":"__typeql_grouping_2"}]);
        let cube = json!({"schema":"User × User cube","axes":[
            {"role":"buyer","key":"__typeql_axis_1","grouping":"__typeql_grouping_1"},
            {"role":"seller","key":"__typeql_axis_2","grouping":"__typeql_grouping_2"}
        ]});
        let transport = json!({"columns":columns,"rows":[
            [null, 7, 0, "9007199254740993", 1],
            ["9007199254740993", 7, 1, null, "0"],
            [null, null, 1, null, 1],
            ["9007199254740993", 7, 0, "9007199254740993", 0],
        ]});
        let result = decode(transport.clone(), &cube).unwrap();
        assert_eq!(result["rows"], json!([[7], [7], [null], [7]]));
        assert_eq!(result["columns"], json!([{"name":"total"}]));
        let identities = result["rowIdentities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| serde_json::from_str::<Value>(id.as_str().unwrap()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            identities,
            vec![
                json!(["User × User cube", [["buyer", "9007199254740993"]]]),
                json!(["User × User cube", [["seller", "9007199254740993"]]]),
                json!(["User × User cube", []]),
                json!([
                    "User × User cube",
                    [
                        ["buyer", "9007199254740993"],
                        ["seller", "9007199254740993"]
                    ]
                ]),
            ]
        );
        let mut reordered = cube.clone();
        reordered["axes"].as_array_mut().unwrap().reverse();
        assert_eq!(decode(transport, &reordered).unwrap(), result);
        assert!(decode(
            json!({"columns":columns,"rows":[[null, 7, 0, null, 1]]}),
            &cube
        )
        .is_err());
    }
}
