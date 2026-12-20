//! Presentation of canonical reads. This path never executes project Lua.
use crate::{
    platform,
    saved::{EditorExplorer, EditorPresentation},
};
use serde_json::{json, Value};
use typeql_core::{
    lua_boundary::DeclarationLocation,
    read_model::{
        Applicability, BindingView, ExpressionView, MethodKind, NamespaceMemberKind,
        NamespaceSources, SymbolicView,
    },
};

fn reference(name: &str, location: Option<&DeclarationLocation>) -> String {
    match location {
        Some(DeclarationLocation { path, line }) => format!(
            "[`{name}`]({}#L{line})",
            platform::file_uri(std::path::Path::new(path))
        ),
        None => format!("`{name}`"),
    }
}

fn binding_label(binding: &BindingView) -> String {
    if binding.namespace.is_empty() {
        return binding.effective_name.clone();
    }
    let namespace = if binding.namespace == "@sdk" {
        "typeql"
    } else {
        &binding.namespace
    };
    let name = format!("{namespace}.{}", binding.exported_name);
    if binding.effective_name == binding.exported_name {
        name
    } else {
        format!("{name} → {}", binding.effective_name)
    }
}

fn explorer_link(explorer: Option<&EditorExplorer>, path: &str, label: &str) -> String {
    let Some(explorer) = explorer else {
        return String::new();
    };
    let fragment = explorer
        .access_token
        .as_ref()
        .map(|token| format!("#typeql-token={token}"))
        .unwrap_or_default();
    format!(
        "[{label}]({}{path}{fragment})",
        explorer.url.trim_end_matches('/')
    )
}

fn declaration_links(explorer: Option<&EditorExplorer>, binding: &BindingView) -> String {
    let Some(address) = binding.saved_address().filter(|_| explorer.is_some()) else {
        return String::new();
    };
    let path = super::web::address::public_path(&address);
    let exact = explorer_link(
        explorer,
        &format!("{}?inspect=1", address.url()),
        "Исследовать объявление в вебе ↗",
    );
    let current = explorer_link(explorer, &path, "Открыть в TypeQL");
    let home = explorer_link(explorer, "/", "Весь проект");
    format!("\n\n{current} · {home}\n\n{exact}")
}

fn binding_text(binding: &BindingView) -> String {
    let mut text = format!(
        "\n\n**Binding:** {}",
        reference(&binding_label(binding), binding.definition.as_ref())
    );
    if let Some(path) = &binding.imported_in {
        text += &format!(
            "\n\n**Imported in:** {}",
            reference(
                path,
                Some(&DeclarationLocation {
                    path: path.clone(),
                    line: 1
                })
            )
        );
    }
    text
}

fn method_groups(
    view: &SymbolicView,
) -> [(
    &[typeql_core::read_model::MethodDescription],
    &str,
    &str,
    &str,
); 2] {
    [
        (&view.functions, "Functions", "TypeQL function", "2_"),
        (
            &view.common_functions,
            "Common functions",
            "Common function",
            "3_",
        ),
    ]
}

#[cfg(test)]
#[test]
fn completion_separates_dot_metrics_from_colon_methods() {
    let doc = serde_json::from_value(json!({
        "kind":"metric", "name":"text", "type":{"key":"String","name":"String"},
        "invertible":false,
        "metrics":[{"name":"alias","typeLabel":"String","applicability":"full",
            "binding":{"cell":"id","namespace":"test","exported_name":"alias","effective_name":"alias"}}],
        "functions":[
            {"name":"lower","kind":"function","capability":"typeql.string","capabilities":[]},
            {"name":"+","kind":"operator","capability":"typeql.operator","capabilities":[]}
        ],
        "commonFunctions":[{"name":"defined","kind":"function","capability":"typeql.metric","capabilities":[]}]
    })).unwrap();
    let labels = |method_access| {
        let presentation = EditorPresentation::Completion {
            prefix: String::new(),
            method_access,
        };
        let completion = render(&presentation, &doc, None, None).unwrap();
        completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["label"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(labels(false), ["alias", "id"]);
    assert_eq!(labels(true), ["lower", "defined"]);
}

#[cfg(test)]
#[test]
fn identity_projections_complete_on_the_typed_value_even_through_an_alias() {
    let doc = serde_json::from_value(json!({
        "kind":"metric", "name":"origin", "type":{"key":"id","name":"TicketKey"},
        "invertible":true, "systemId":true, "metrics":[], "functions":[], "commonFunctions":[]
    }))
    .unwrap();
    let completion = |prefix: &str| {
        let presentation = EditorPresentation::Completion {
            prefix: prefix.into(),
            method_access: false,
        };
        let response = render(&presentation, &doc, None, None).unwrap();
        response["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["label"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(completion(""), ["id", "key", "type"]);
    assert_eq!(completion("k"), ["key"]);
}

fn location_json(location: &DeclarationLocation) -> Value {
    let line = location.line - 1;
    let uri = platform::file_uri(std::path::Path::new(&location.path));
    let position = json!({"line":line,"character":0});
    json!({"uri":uri,"range":{"start":position,"end":position}})
}

fn namespace_text(sources: &NamespaceSources) -> String {
    let mut text = format!("**namespace:** `{}`", sources.name);
    if !sources.files.is_empty() {
        text += "\n\n**Объявления в файлах**\n";
        for (path, location) in &sources.files {
            let label = format!("{path}:{}", location.line);
            text += &format!("\n- {}", reference(&label, Some(location)));
        }
    }
    text
}

pub(crate) fn namespace_navigation(
    presentation: &EditorPresentation,
    sources: &NamespaceSources,
) -> Value {
    match presentation {
        EditorPresentation::Hover { identifier, .. } => {
            json!({"contents":{"kind":"markdown","value":namespace_text(sources)},"range":identifier.range})
        }
        EditorPresentation::Definition { .. } => match sources.files.len() {
            0 => Value::Null,
            1 => location_json(sources.files.first_key_value().unwrap().1),
            _ => Value::Array(sources.files.values().map(location_json).collect()),
        },
        EditorPresentation::Completion { .. } => unreachable!("completion needs members"),
    }
}

pub(crate) fn render(
    presentation: &EditorPresentation,
    doc: &ExpressionView,
    explorer: Option<&EditorExplorer>,
    call_sources: Option<&NamespaceSources>,
) -> Option<Value> {
    let symbolic = match doc {
        ExpressionView::Dimension(view) | ExpressionView::Metric(view) => Some(view),
        _ => None,
    };
    let definition = match doc {
        ExpressionView::Function(view) => view.declaration.as_ref().map(|entry| &entry.definition),
        ExpressionView::Table(view) => view.definition.as_ref(),
        _ => symbolic.and_then(|view| view.declaration.as_ref()?.definition.as_ref()),
    };
    if let EditorPresentation::Hover {
        identifier,
        method: true,
    } = presentation
    {
        let name = identifier.name.as_str();
        let entry = match doc {
            ExpressionView::Table(table) => {
                table.methods.iter().find(|entry| entry.name == name)?
            }
            _ => {
                let view = symbolic?;
                view.functions
                    .iter()
                    .chain(&view.common_functions)
                    .find(|entry| entry.name == name && entry.kind == MethodKind::Function)?
            }
        };
        let arguments = match &entry.signature {
            Some(signature) if signature.max_arguments == Some(0) => "()",
            Some(_) => "(...)",
            None => "",
        };
        let mut text = format!(
            "**method:** `{name}{arguments}`\n\n**Capability:** `{}`",
            entry.capability
        );
        if let Some(signature) = &entry.signature {
            text += &format!("\n\n**Result:** `{}`", signature.result);
            let min = signature.min_arguments;
            text += &format!(
                "\n\n**Arguments:** {}",
                match signature.max_arguments {
                    Some(max) if max == min => min.to_string(),
                    Some(max) => format!("{min}–{max}"),
                    None => format!("{min} or more"),
                }
            );
        }
        return Some(json!({"contents":{"kind":"markdown","value":text},"range":identifier.range}));
    }
    if let EditorPresentation::Definition { method } = presentation {
        let Some(location) = definition.filter(|location| !method && location.line > 0) else {
            return Some(Value::Null);
        };
        return Some(location_json(location));
    }
    if let EditorPresentation::Completion {
        prefix,
        method_access,
    } = presentation
    {
        let mut items = Vec::new();
        match doc {
            ExpressionView::Namespace {
                name: namespace,
                members,
            } if !method_access => {
                for entry in members
                    .iter()
                    .filter(|entry| entry.name.starts_with(prefix))
                {
                    let kind = match entry.kind {
                        NamespaceMemberKind::Dimension => 7,
                        NamespaceMemberKind::Function => 3,
                        NamespaceMemberKind::Expression => 9,
                        NamespaceMemberKind::Table => 22,
                    };
                    let name = &entry.name;
                    let mut item = json!({"label":name,"kind":kind,"detail":entry.type_label,"sortText":format!("1_{name}")});
                    if explorer.is_some()
                        && matches!(entry.kind, NamespaceMemberKind::Dimension)
                        && namespace != "typeql"
                    {
                        let path = format!(
                            "/m/{}",
                            crate::web::address::encode(&format!("{namespace}.{name}"))
                        );
                        item["documentation"] = json!({"kind":"markdown","value": explorer_link(explorer, &path, "Открыть в TypeQL")});
                    }
                    items.push(item);
                }
            }
            ExpressionView::Table(table) if *method_access => {
                for entry in table
                    .methods
                    .iter()
                    .filter(|entry| entry.name.starts_with(prefix))
                {
                    let name = &entry.name;
                    items.push(json!({"label":name,"kind":2,"detail":"Table function","sortText":format!("3_{name}")}));
                }
            }
            ExpressionView::Metric(view)
            | ExpressionView::Dimension(view)
            | ExpressionView::Table(typeql_core::read_model::TableView { rows: view, .. }) => {
                if !method_access {
                    // Built-in projections have no user declaration, import or SQL column.
                    // Keep them out of the selected metric list and the returned schema.
                    let mut field = |name: &str, detail: &str| {
                        if name.starts_with(prefix) {
                            items.push(json!({"label":name,"kind":5,"detail":detail,"sortText":format!("1_{name}")}));
                        }
                    };
                    field("id", "System ID · (type, key)");
                    if view.system_id {
                        field("key", "Flat tuple of primitive key components");
                        field("type", "Concrete fact type");
                    }
                    for (name, ty) in &view.roles {
                        if name != "id" {
                            field(name, &format!("{ty} · tuple field"));
                        }
                    }
                    for entry in view
                        .metrics
                        .iter()
                        .filter(|entry| {
                            entry.name.starts_with(prefix)
                                && entry.name != "id"
                                && !view.roles.contains_key(&entry.name)
                                && !(view.system_id && matches!(entry.name.as_str(), "key" | "type"))
                        })
                    {
                        let name = &entry.name;
                        let sort = match entry.applicability {
                            Applicability::Full => 1,
                            Applicability::Partial => 2,
                        };
                        let location = entry
                            .definition
                            .as_ref()
                            .map_or_else(String::new, |location| {
                                format!("\n\n{}", reference("Declared at", Some(location)))
                            });
                        let detail = format!(
                            "{} · {} · {}",
                            entry.type_label,
                            entry.applicability.name(),
                            binding_label(&entry.binding)
                        );
                        let documentation = format!(
                            "{}{}{}{}",
                            entry.description.as_deref().unwrap_or(""),
                            binding_text(&entry.binding),
                            location,
                            declaration_links(explorer, &entry.binding)
                        );
                        items.push(json!({"label":name,"kind":5,"detail":detail,"sortText":format!("{sort}_{name}"),"documentation":{"kind":"markdown","value":documentation}}));
                    }
                } else {
                    for (entries, _, title, sort) in method_groups(view) {
                        for entry in entries.iter().filter(|entry| {
                            entry.kind == MethodKind::Function && entry.name.starts_with(prefix)
                        }) {
                            let capability = entry
                                .capability
                                .trim_start_matches("typeql.")
                                .split('_')
                                .map(|s| {
                                    let mut chars = s.chars();
                                    chars
                                        .next()
                                        .map(|c| {
                                            c.to_uppercase().collect::<String>() + chars.as_str()
                                        })
                                        .unwrap_or_default()
                                })
                                .collect::<Vec<_>>()
                                .join("");
                            let name = &entry.name;
                            items.push(json!({"label":name,"kind":2,"detail":format!("{title} · {capability}"),"sortText":format!("{sort}{name}")}));
                        }
                    }
                }
            }
            _ => {}
        }
        items.sort_by(|a, b| a["sortText"].as_str().cmp(&b["sortText"].as_str()));
        return Some(json!({"isIncomplete":false,"items":items}));
    }
    let (name, mut text) = match doc {
        ExpressionView::Table(table) => {
            let mut text = format!(
                "**table:** `{}`\n\n**Rows:** {}",
                table.storage,
                reference(
                    &table.rows.r#type.name,
                    table.rows.r#type.definition.as_ref()
                )
            );
            if let Some(binding) = &table.binding {
                text += &format!(
                    "\n\n**Binding:** {}",
                    reference(binding, table.definition.as_ref())
                );
            }
            if !table.columns.is_empty() {
                let columns = table
                    .columns
                    .iter()
                    .map(|column| format!("`{column}`"))
                    .collect::<Vec<_>>();
                text += &format!("\n\n**Columns**\n{}", columns.join(", "));
            }
            text += "\n\n`t.name` reads the metric `name` of the rows.";
            if !table.rows.metrics.is_empty() {
                text += "\n\n**Metrics**";
                for entry in &table.rows.metrics {
                    text += &format!(
                        "\n- {}: {} — {} · {}",
                        reference(&entry.name, entry.definition.as_ref()),
                        reference(&entry.type_label, None),
                        entry.applicability.name(),
                        binding_label(&entry.binding)
                    );
                }
            }
            let methods = table
                .methods
                .iter()
                .map(|entry| format!("`{}()`", entry.name))
                .collect::<Vec<_>>();
            text += &format!("\n\n**Functions**\n{}", methods.join(", "));
            let EditorPresentation::Hover { identifier, .. } = presentation else {
                return None;
            };
            return Some(
                json!({"contents":{"kind":"markdown","value":text},"range":identifier.range}),
            );
        }
        ExpressionView::Namespace { name, .. } => {
            return Some(
                json!({"contents":{"kind":"markdown","value":format!("**namespace:** `{name}`")}}),
            );
        }
        ExpressionView::Function(view) => (&view.name, "**function:** `Lua function`".to_owned()),
        ExpressionView::Fact { name, r#type } => (
            name,
            format!(
                "**fact:** {}",
                reference(&r#type.name, r#type.definition.as_ref())
            ),
        ),
        ExpressionView::Dimension(view) | ExpressionView::Metric(view) => {
            let kind = if matches!(doc, ExpressionView::Dimension(_)) {
                "dimension"
            } else {
                "metric"
            };
            let result = reference(&view.r#type.name, view.r#type.definition.as_ref());
            let mut text = format!("**{kind}:** {result}");
            if let Some(domain) = &view.domain {
                text += &format!(
                    "\n\n**Domain:** {} → {result}",
                    reference(&domain.name, domain.definition.as_ref())
                );
            }
            if view.system_id {
                text += "\n\n`.type` gives the concrete fact type. `.key` gives the flat key tuple.";
            }
            (&view.name, text)
        }
    };
    if let Some(definition) = definition {
        text += &format!("\n\nDeclared at {}", reference(name, Some(definition)));
    }
    if let Some(declaration) = symbolic.and_then(|view| view.declaration.as_ref()) {
        let binding = &declaration.binding;
        text += &binding_text(binding);
        text += &declaration_links(explorer, binding);
        if let Some(formula) = &declaration.formula {
            text += &format!("\n\n**TypeQL**\n\n    {}", formula.replace('\n', "\n    "));
        }
        if let Some(description) = &declaration.description {
            text += &format!("\n\n{description}");
        }
    }
    if let ExpressionView::Function(view) = doc {
        if let Some(description) = view
            .declaration
            .as_ref()
            .and_then(|declaration| declaration.description.as_ref())
        {
            text += &format!("\n\n{description}");
        }
        let details = view
            .declaration
            .as_ref()
            .and_then(|declaration| declaration.details.as_ref());
        let mut parameters = view
            .parameters
            .iter()
            .filter(|name| {
                details.is_none_or(|details| {
                    details.fallbacks.get(*name) != Some(&true)
                        && details
                            .documentation
                            .as_ref()
                            .and_then(|doc| doc.parameters.get(*name))
                            .is_none_or(|parameter| {
                                !parameter.optional && parameter.default.is_none()
                            })
                })
            })
            .map(String::as_str)
            .collect::<Vec<_>>();
        if view.variadic {
            parameters.push("...");
        }
        text += &format!("\n\n```lua\n{name}({})\n```", parameters.join(", "));
        if let Some(sources) = call_sources {
            text += &format!("\n\n{}", namespace_text(sources));
        }
    }
    if let Some(view) = symbolic {
        if view.invertible {
            text += "\n\nInvertible on its image.";
        }
        if !view.metrics.is_empty() {
            text += "\n\n**Metrics**";
            for entry in &view.metrics {
                text += &format!(
                    "\n- {}: {} — {} · {}",
                    reference(&entry.name, entry.definition.as_ref()),
                    reference(&entry.type_label, None),
                    entry.applicability.name(),
                    binding_label(&entry.binding)
                );
            }
        }
        for (entries, title, _, _) in method_groups(view) {
            if !entries.is_empty() {
                let names = entries
                    .iter()
                    .map(|entry| format!("`{}()`", entry.name))
                    .collect::<Vec<_>>();
                text += &format!("\n\n**{title}**\n{}", names.join(", "));
            }
        }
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
            let packet: ExpressionView = serde_json::from_value(json!({
                "kind":"metric","name":"renamed","type":{"name":"Number","key":"number"},
                "invertible":false,"metrics":[],"functions":[],"commonFunctions":[],
                "binding":binding,"definition":{"path":"/sample.lua","line":3}
            }))
            .unwrap();
            let rendered = render(&hover(), &packet, Some(&explorer), None).unwrap();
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
        let unnamed: ExpressionView = serde_json::from_value(json!({
            "kind":"metric","name":"x","type":{"name":"Number","key":"number"},
            "invertible":false,"metrics":[],"functions":[],"commonFunctions":[]
        }))
        .unwrap();
        assert!(!render(&hover(), &unnamed, Some(&explorer), None)
            .unwrap()
            .to_string()
            .contains("/c/"));
    }
}
