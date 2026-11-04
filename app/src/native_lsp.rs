//! Presentation of canonical reads. This path never executes project Lua.
use crate::{platform, protocol::Explorer};
use serde_json::{json, Value};
fn reference(name: &str, location: &Value) -> String {
    match (location["path"].as_str(), location["line"].as_u64()) {
        (Some(path), Some(line)) => format!(
            "[`{name}`]({}#L{line})",
            platform::file_uri(std::path::Path::new(path))
        ),
        _ => format!("`{name}`"),
    }
}
pub(crate) fn render(
    operation: &str,
    request: &Value,
    packet: &Value,
    explorer: Option<&Explorer>,
) -> Option<Value> {
    if packet["runtime_required"] == true {
        return None;
    }
    if packet["freshness"]["state"] == "preparing" {
        return Some(match operation {
            "completion" => {
                json!({"isIncomplete":true,"items":[],"data":{"freshness":packet["freshness"]}})
            }
            "definition" => json!([]),
            "hover" => {
                json!({"contents":{"kind":"markdown","value":"Модель пересчитывается; объявление ещё не опубликовано."},"data":{"freshness":packet["freshness"]}})
            }
            _ => return None,
        });
    }
    if operation == "hover"
        && matches!(
            packet["object"]["kind"].as_str(),
            Some("Project" | "Group" | "Namespace" | "Module")
        )
    {
        return Some(Value::Null);
    }
    let doc = &packet["descriptor"];
    let kind = doc["kind"].as_str()?;
    let freshness = packet["freshness"].clone();
    if operation == "definition" {
        let location = &doc["definition"];
        let Some((path, line)) = location["path"]
            .as_str()
            .zip(location["line"].as_u64().filter(|line| *line > 0))
        else {
            return Some(Value::Null);
        };
        let line = line - 1;
        return Some(
            json!({"uri":platform::file_uri(std::path::Path::new(path)),"range":{"start":{"line":line,"character":0},"end":{"line":line,"character":0}},"data":{"freshness":freshness}}),
        );
    }
    if operation == "completion" {
        let prefix = request["syntax"]["prefix"].as_str().unwrap_or("");
        let mut items = Vec::new();
        if kind == "namespace" {
            for entry in doc["members"].as_array().into_iter().flatten() {
                let name = entry["name"].as_str()?;
                if name.starts_with(prefix) {
                    items.push(json!({"label":name,"kind":if entry["kind"]=="Dimension"{7}else if entry["kind"]=="Function"{3}else{9},"detail":entry["typeLabel"],"sortText":format!("1_{name}")}));
                }
            }
        } else {
            if request["syntax"]["method_access"] != true {
                for entry in doc["metrics"].as_array().into_iter().flatten() {
                    let name = entry["name"].as_str()?;
                    if name.starts_with(prefix) {
                        items.push(json!({"label":name,"kind":5,"detail":format!("{} · {} · {}",entry["typeLabel"].as_str().unwrap_or("?"),entry["applicability"].as_str().unwrap_or("full"),entry["origin"].as_str().unwrap_or("declared")),"sortText":format!("1_{name}"),"documentation":{"kind":"markdown","value":format!("{}{}",entry["description"].as_str().unwrap_or(""),if entry["definition"].is_object(){format!("\n\n{}",reference("Declared at",&entry["definition"]))}else{String::new()})}}));
                    }
                }
            }
            for (field, title, sort) in [
                ("functions", "TypeQL function", "2_"),
                ("commonFunctions", "Common function", "3_"),
            ] {
                for entry in doc[field].as_array().into_iter().flatten() {
                    let name = entry["name"].as_str()?;
                    if name.starts_with(prefix) {
                        let capability = entry["capability"]
                            .as_str()
                            .unwrap_or("")
                            .trim_start_matches("typeql.")
                            .split('_')
                            .map(|s| {
                                let mut chars = s.chars();
                                chars
                                    .next()
                                    .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                                    .unwrap_or_default()
                            })
                            .collect::<Vec<_>>()
                            .join("");
                        items.push(json!({"label":name,"kind":if entry["kind"]=="operator"{24}else{2},"detail":format!("{title} · {capability}"),"sortText":format!("{sort}{name}")}));
                    }
                }
            }
        }
        items.sort_by(|a, b| a["sortText"].as_str().cmp(&b["sortText"].as_str()));
        return Some(
            json!({"isIncomplete":freshness["state"]=="stale","items":items,"data":{"freshness":freshness}}),
        );
    }
    if operation != "hover" || kind == "namespace" {
        return None;
    }
    let name = doc["name"].as_str().unwrap_or("");
    let mut text = if kind == "function" {
        "**function:** `Lua function`".to_owned()
    } else {
        format!(
            "**{kind}:** {}",
            reference(
                doc["type"]["name"].as_str().unwrap_or(name),
                &doc["type"]["definition"]
            )
        )
    };
    if doc["domain"].is_object() {
        text += &format!(
            "\n\n**Domain:** {} → {}",
            reference(
                doc["domain"]["name"].as_str().unwrap_or("?"),
                &doc["domain"]["definition"]
            ),
            reference(
                doc["type"]["name"].as_str().unwrap_or("?"),
                &doc["type"]["definition"]
            )
        );
    }
    if doc["definition"].is_object() {
        text += &format!("\n\nDeclared at {}", reference(name, &doc["definition"]));
    }
    if let Some(description) = doc["description"].as_str() {
        text += &format!("\n\n{description}");
    }
    if kind == "function" {
        let mut parameters = doc["parameters"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|name| {
                doc["fallbacks"][*name] != true
                    && doc["documentation"]["parameters"][*name]["optional"] != true
                    && doc["documentation"]["parameters"][*name]
                        .get("default")
                        .is_none()
            })
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if doc["variadic"] == true {
            parameters.push("...".into());
        }
        text += &format!("\n\n```lua\n{name}({})\n```", parameters.join(", "));
    }
    if doc["invertible"] == true {
        text += "\n\nInvertible on its image.";
    }
    if let Some(metrics) = doc["metrics"].as_array().filter(|m| !m.is_empty()) {
        text += "\n\n**Metrics**";
        for entry in metrics {
            text += &format!(
                "\n- {}: {} — full{}",
                reference(entry["name"].as_str().unwrap_or(""), &entry["definition"]),
                reference(
                    entry["typeLabel"].as_str().unwrap_or("?"),
                    &entry["typeDefinition"]
                ),
                entry["origin"]
                    .as_str()
                    .map(|s| format!(" · {s}"))
                    .unwrap_or_default()
            );
        }
    }
    for (field, title) in [
        ("functions", "Functions"),
        ("commonFunctions", "Common functions"),
    ] {
        let names = doc[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e["name"].as_str())
            .map(|n| format!("`{n}()`"))
            .collect::<Vec<_>>();
        if !names.is_empty() {
            text += &format!("\n\n**{title}**\n{}", names.join(", "));
        }
    }
    if let Some(code) = doc["formula"]["code"].as_str() {
        text += &format!("\n\n**Expression**\n```lua\n{code}\n```");
    }
    if let Some(explorer) = explorer {
        if request["locator"].is_object() {
            let encoded = serde_json::to_vec(&request["locator"])
                .ok()?
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            let path = format!("/e/{encoded}");
            text+=&format!("\n\n[Исследовать dimension или метрику в вебе ↗]({})\n\n[Открыть SQL и результат ↗]({})",explorer.browser_link(&(path.clone()+"?inspect=1")),explorer.browser_link(&path));
        }
    }
    if freshness["state"] == "stale" {
        text+=&format!("\n\n_Модель пересчитывается, данные опубликованного снимка {} могут быть устаревшими._",freshness["revision"]);
    }
    Some(
        json!({"contents":{"kind":"markdown","value":text},"range":request["syntax"]["identifier"]["range"],"data":{"freshness":freshness}}),
    )
}
