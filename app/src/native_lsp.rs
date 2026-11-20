//! Presentation of canonical reads. This path never executes project Lua.
use crate::{
    platform,
    saved::{EditorExplorer, EditorPresentation},
};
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
fn binding_label(binding: &Value) -> String {
    let Some(namespace) = binding["namespace"].as_str() else {
        return "declared".into();
    };
    let exported = binding["exported_name"].as_str().unwrap_or("");
    let effective = binding["effective_name"].as_str().unwrap_or(exported);
    let name = format!(
        "{}.{exported}",
        if namespace == "@sdk" {
            "typeql"
        } else {
            namespace
        }
    );
    if effective == exported {
        name
    } else {
        format!("{name} → {effective}")
    }
}
fn binding_text(binding: &Value) -> String {
    if !binding.is_object() {
        return String::new();
    }
    let mut text = format!(
        "\n\n**Binding:** {}",
        reference(&binding_label(binding), &binding["definition"])
    );
    if let Some(path) = binding["imported_in"].as_str() {
        text += &format!(
            "\n\n**Imported in:** {}",
            reference(path, &json!({"path":path,"line":1}))
        );
    }
    text
}
pub(crate) fn render(
    presentation: &EditorPresentation,
    doc: &Value,
    explorer: Option<&EditorExplorer>,
) -> Option<Value> {
    let kind = doc["kind"].as_str()?;
    if let EditorPresentation::Hover {
        identifier,
        method: true,
    } = presentation
    {
        let name = identifier.name.as_str();
        let entry = ["functions", "commonFunctions"]
            .into_iter()
            .flat_map(|field| doc[field].as_array().into_iter().flatten())
            .find(|entry| entry["name"] == name && entry["kind"] == "function")?;
        let arguments = if entry["signature"]["max_arguments"] == 0 {
            "()"
        } else if entry["signature"].is_object() {
            "(...)"
        } else {
            ""
        };
        let mut text = format!(
            "**method:** `{name}{arguments}`\n\n**Capability:** `{}`",
            entry["capability"].as_str()?
        );
        if let Some(result) = entry["signature"]["result"].as_str() {
            text += &format!("\n\n**Result:** `{result}`");
        }
        if let Some(min) = entry["signature"]["min_arguments"].as_u64() {
            let max = entry["signature"]["max_arguments"].as_u64();
            text += &format!(
                "\n\n**Arguments:** {}",
                match max {
                    Some(max) if max == min => min.to_string(),
                    Some(max) => format!("{min}–{max}"),
                    None => format!("{min} or more"),
                }
            );
        }
        return Some(json!({"contents":{"kind":"markdown","value":text},"range":identifier.range}));
    }
    if let EditorPresentation::Definition { method } = presentation {
        if *method {
            return Some(Value::Null);
        }
        let location = &doc["definition"];
        let Some((path, line)) = location["path"]
            .as_str()
            .zip(location["line"].as_u64().filter(|line| *line > 0))
        else {
            return Some(Value::Null);
        };
        let line = line - 1;
        return Some(
            json!({"uri":platform::file_uri(std::path::Path::new(path)),"range":{"start":{"line":line,"character":0},"end":{"line":line,"character":0}}}),
        );
    }
    if let EditorPresentation::Completion {
        prefix,
        method_access,
    } = presentation
    {
        let prefix = prefix.as_str();
        let mut items = Vec::new();
        if kind == "namespace" {
            for entry in doc["members"].as_array().into_iter().flatten() {
                let name = entry["name"].as_str()?;
                if name.starts_with(prefix) {
                    items.push(json!({"label":name,"kind":if entry["kind"]=="Dimension"{7}else if entry["kind"]=="Function"{3}else{9},"detail":entry["typeLabel"],"sortText":format!("1_{name}")}));
                }
            }
        } else {
            if !*method_access {
                for entry in doc["metrics"].as_array().into_iter().flatten() {
                    let name = entry["name"].as_str()?;
                    if name.starts_with(prefix) {
                        items.push(json!({"label":name,"kind":5,"detail":format!("{} · {} · {}",entry["typeLabel"].as_str().unwrap_or("?"),entry["applicability"].as_str().unwrap_or("full"),binding_label(&entry["binding"])),"sortText":format!("{}_{name}",if entry["applicability"]=="partial"{"2"}else{"1"}),"documentation":{"kind":"markdown","value":format!("{}{}{}",entry["description"].as_str().unwrap_or(""),binding_text(&entry["binding"]),if entry["definition"].is_object(){format!("\n\n{}",reference("Declared at",&entry["definition"]))}else{String::new()})}}));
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
        return Some(json!({"isIncomplete":false,"items":items}));
    }
    if kind == "namespace" {
        return Some(
            json!({"contents":{"kind":"markdown","value":format!("**namespace:** `{}`",doc["name"].as_str().unwrap_or(""))}}),
        );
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
    text += &binding_text(&doc["binding"]);
    if let Some(explorer) = explorer {
        let binding = &doc["binding"];
        if let Ok(address) = typeql_protocol::protocol::SavedAddress::parse(
            &json!({"cell":binding["cell"],"namespace":binding["namespace"],"name":binding["exported_name"],"domain":binding["domain"]}),
        ) {
            text += &format!(
                "\n\n[Исследовать объявление в вебе ↗]({}?inspect=1{})",
                explorer.url.trim_end_matches('/').to_owned() + &address.url(),
                explorer
                    .access_token
                    .as_ref()
                    .map(|token| format!("#typeql-token={token}"))
                    .unwrap_or_default()
            );
        }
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
                "\n- {}: {} — {}{}",
                reference(entry["name"].as_str().unwrap_or(""), &entry["definition"]),
                reference(
                    entry["typeLabel"].as_str().unwrap_or("?"),
                    &entry["typeDefinition"]
                ),
                entry["applicability"].as_str().unwrap_or("full"),
                format!(" · {}", binding_label(&entry["binding"]))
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
    let EditorPresentation::Hover { identifier, .. } = presentation else {
        return None;
    };
    Some(json!({"contents":{"kind":"markdown","value":text},"range":identifier.range}))
}

#[cfg(test)]
mod saved_link_tests {
    use super::*;
    fn hover() -> EditorPresentation {
        use crate::syntax::{Identifier, Position, Range};
        let position = Position {
            line: 0,
            character: 0,
        };
        EditorPresentation::Hover {
            method: false,
            identifier: Identifier {
                name: "renamed".into(),
                range: Range {
                    start: position,
                    end: position,
                },
            },
        }
    }
    #[test]
    fn hover_links_exact_selected_name_and_candidate_cell_only() {
        let explorer = EditorExplorer {
            url: "http://localhost:4311".into(),
            access_token: Some("token".into()),
        };
        let cell = "ab".repeat(32);
        for name in ["first", "second"] {
            let binding = json!({"cell":cell,"namespace":"sample","exported_name":name,"effective_name":"renamed","definition":{"path":"/sample.lua","line":3}});
            let packet = json!({"kind":"metric","name":"renamed","type":{"name":"Number"},"binding":binding});
            let rendered = render(&hover(), &packet, Some(&explorer)).unwrap();
            let text = rendered["contents"]["value"].as_str().unwrap();
            let address = typeql_protocol::protocol::SavedAddress {
                cell: cell.clone(),
                namespace: "sample".into(),
                name: name.into(),
                domain: None,
            };
            assert!(
                text.contains(&format!("{}?inspect=1#typeql-token=token", address.url())),
                "{text}"
            );
            assert!(text.contains("Исследовать объявление"));
            assert!(!text.contains("SQL"));
        }
        let unnamed = json!({"kind":"metric","name":"x","type":{"name":"Number"}});
        assert!(!render(&hover(), &unnamed, Some(&explorer))
            .unwrap()
            .to_string()
            .contains("/c/"));
    }
}
