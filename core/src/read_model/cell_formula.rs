//! Inspection and Explorer project saved recipes into the client document shape.
use crate::{
    semantic_plan::{
        values::{Completed, Value as CellValue},
        LiteralKind,
    },
    storage::{
        cell_operation::{self, FieldKind, Method, Operation, SetRecipe, TableKey},
        CellFormula,
    },
};
use serde::Serialize;
use serde_json::{json, Value};

// These typed responses retain the saved recipe and result until the
// browser or inspector serializes the historical presentation fields.
#[derive(Clone, Debug)]
pub struct InspectedFormula(pub(crate) CellFormula);

impl Serialize for InspectedFormula {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        view(&self.0).serialize(serializer)
    }
}

#[derive(Debug)]
pub struct InspectedResult(pub(crate) Completed);

impl Serialize for InspectedResult {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        result(&self.0).serialize(serializer)
    }
}

fn view(formula: &CellFormula) -> Value {
    use Operation::*;
    let (operation, literals) = match &formula.operation {
        Set(recipe) => (
            "set",
            match recipe {
                SetRecipe::Base(identity) => json!({"base_identity":identity}),
                SetRecipe::Subset(declaration) => json!({"declaration":declaration}),
                SetRecipe::Structural(dtype) => json!({"structural":dtype}),
                SetRecipe::Node(node) => set_recipe(node),
            },
        ),
        SetExpression { operator, fields } => (
            "set-expression",
            json!({"operator":operator,"fields":fields}),
        ),
        Dimension {
            declaration,
            identity,
        } => (
            "dimension",
            json!({"namespace":declaration.namespace,"source":declaration.name,"identity":identity}),
        ),
        SourceField {
            key,
            kind,
            unique,
            unused,
        } => {
            let operation = match kind {
                FieldKind::Source => "source-field",
                FieldKind::Identity => "identity-field",
                FieldKind::IdentityRepresentation => "identity-representation",
            };
            (
                operation,
                json!({"declaration":key,"column":key.name,"unique":unique,"unused":unused}),
            )
        }
        Formula {
            unique,
            cube_measure,
        } => {
            let mut literals = json!({"unique":unique});
            if *cube_measure {
                literals["cube_measure"] = Value::Bool(true);
            }
            ("formula", literals)
        }
        LiftLiteral => ("formula", Value::Null),
        Literal(datum) => ("literal", Value::from(datum.clone())),
        TypedLiteral {
            value,
            singleton,
            duration,
        } => {
            let value = Value::from(value.clone());
            let literals = if *duration {
                json!({"value":value,"duration":true})
            } else {
                json!({"value":value,"singleton":singleton})
            };
            ("typed-literal", literals)
        }
        Member(member) => {
            let mut literals = match &member.scope {
                Some(scope) => {
                    json!({"lookup":{"name":member.name,"method":null,"file_scope":scope.key,"qualified":scope.qualified}})
                }
                None if member.name.is_some() => {
                    json!({"lookup":{"name":member.name,"candidates":[]}})
                }
                None => json!({}),
            };
            if member.projection {
                literals["projection"] = Value::Bool(true);
            }
            if let Some(path) = &member.path {
                literals["path"] = json!(path);
            }
            if let Some(condition) = &member.condition {
                literals["lookup"]["condition"] = json!(condition);
            }
            ("member", literals)
        }
        Interface(interface) => {
            let method = if interface.name.is_none() {
                "interface"
            } else {
                "resolve"
            };
            let path = match interface.paths.as_slice() {
                [path] => json!(path),
                _ => Value::Null,
            };
            let scope = &interface.scope;
            let mut literals = json!({
                "lookup":{"name":interface.name,"method":method,"file_scope":scope.key,"qualified":scope.qualified},
                "members":interface.members,"paths":interface.paths,"path":path,
            });
            if let Some(condition) = &interface.condition {
                literals["lookup"]["condition"] = json!(condition);
            }
            ("lookup-read", literals)
        }
        NamedValue { key, condition } => {
            let mut lookup = json!({"method":"value","binding":key});
            if let Some(condition) = condition {
                lookup["condition"] = json!(condition);
            }
            ("lookup-read", json!({"lookup":lookup}))
        }
        MetricFamily { key, groups } => {
            let mut literals = json!(key);
            if let Some(groups) = groups {
                literals["groups"] = json!(groups);
            }
            ("metric-family", literals)
        }
        Namespace(name) => ("namespace", json!(name)),
        CodeExport(key) => ("code-export", json!(key)),
        Composition(names) => ("composition", json!(names)),
        Scope(scope) => ("scope", json!(scope)),
        Binary { operator, operands } => {
            let literals = operands
                .each_ref()
                .map(|operand| operand.as_ref().map_or(Value::Null, scalar));
            ("binary", json!({"operator":operator,"literals":literals}))
        }
        Unary(operator) => ("unary", json!(operator)),
        Call {
            method: Method::Literal,
            ..
        } => ("call", json!({"method":"literal"})),
        Call { method, arguments } => {
            let arguments = arguments.iter().map(argument).collect::<Vec<_>>();
            (
                "call",
                json!({"method":method.name(),"arguments":arguments}),
            )
        }
        Case => ("case", Value::Null),
        OneOf => ("one-of", Value::Null),
        Product {
            pair,
            named,
            fields,
        } => {
            let values = fields
                .iter()
                .map(|field| {
                    let mut item = json!({"value":argument(&field.value)});
                    if let Some(name) = &field.name {
                        item["name"] = json!(name);
                    }
                    item
                })
                .collect::<Vec<_>>();
            (
                if *pair { "pair" } else { "tuple" },
                json!({"named":named,"values":values}),
            )
        }
        Defined => ("defined", Value::Null),
        GroupKey(index) => ("group-key", json!(index)),
        Witness => ("witness", Value::Null),
        CubePopulation(by) => ("cube-population", json!({"by":argument(by)})),
        CubeAxis(role) => ("cube-axis", json!(role)),
        CubeLevel => ("cube-level", Value::Null),
        ImplementationRead(binding) => ("implementation-read", json!({"binding":binding})),
        ImplementationColumn(column) => ("implementation-column", json!({"column":column})),
        Error(message) => ("error", json!(message)),
        #[cfg(test)]
        Fixture(name, value) => (name.as_str(), Value::from(value.clone())),
    };
    json!({"operation":operation,"inputs":formula.inputs,"literals":literals})
}

fn set_recipe(node: &crate::sets::Node<usize>) -> Value {
    use crate::sets::{Node, Predicate};
    let mut recipe = match node {
        Node::Empty | Node::Any => json!({}),
        Node::Union { parts } | Node::Intersection { parts } => json!({"parts":parts}),
        Node::Product {
            left,
            right,
            fields,
        } => json!({"left":left,"right":right,"fields":fields}),
        Node::Literal { primitive, value } => {
            json!({"primitive":primitive,"value":value})
        }
        Node::Negate { parent } => json!({"parent":parent}),
        Node::Refinement {
            parent,
            predicate: Predicate::Integer,
        } => json!({"parent":parent,"predicate":"integer"}),
        Node::Refinement {
            parent,
            predicate: Predicate::Temporal { kind, unit, step },
        } => {
            json!({"parent":parent,"temporal":kind,"unit":unit.map(|unit| unit.name()),"step":step})
        }
    };
    recipe["tag"] = json!(node.tag());
    recipe
}

fn scalar(scalar: &cell_operation::Scalar) -> Value {
    let kind = match scalar.kind {
        LiteralKind::Null => "nil",
        LiteralKind::Boolean => "boolean",
        LiteralKind::Number => "number",
        LiteralKind::String => "string",
    };
    json!({"kind":kind,"value":Value::from(scalar.value.clone())})
}

fn argument(value: &cell_operation::Argument) -> Value {
    use cell_operation::Argument::*;
    match value {
        Input(index) => json!({"input":index}),
        Dimension(index) => json!({"dimension":index}),
        Scalar(value) => scalar(value),
        Table(entries) => {
            let entries = entries
                .iter()
                .map(|(key, value)| {
                    let key = match key {
                        TableKey::Index(index) => format!("n:{index}"),
                        TableKey::Name(name) => format!("s:{name}"),
                        TableKey::Other(key) => key.clone(),
                    };
                    (key, argument(value))
                })
                .collect::<serde_json::Map<_, _>>();
            json!({"kind":"table","entries":entries})
        }
    }
}

fn result(value: &Completed) -> Value {
    match &value.value {
        CellValue::Error(error) => json!({
            "value":{"Error":error.as_str()},"type":value.r#type,"type_hash":value.type_hash,
        }),
        _ => json!(value),
    }
}
