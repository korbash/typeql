//! Owned static types. No cell/native handles occur in a type's normal form:
//! changing a formula while retaining its type therefore retains type_hash.
use super::identity::{BaseIdentity, NominalDeclKey};
use crate::sets::{Engine, Node};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) enum Type {
    #[default]
    Absent,
    Storage(String),
    Base(BaseIdentity),
    OpaqueSubset {
        declaration: NominalDeclKey,
        parent: Box<Type>,
    },
    Set(Box<Node<Type>>),
    Cube(CubeSchema),
    CubeLevel(Option<BTreeMap<String, bool>>),
}

/// Roles identify axes. Rollable roles vary independently, which describes
/// the allowed role sets without storing their exponential expansion.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct CubeSchema {
    pub roles: BTreeMap<String, CubeAxis>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct CubeAxis {
    pub dtype: Type,
    pub rolled: bool,
}
type Result<T> = std::result::Result<T, crate::CoreError>;
impl Type {
    pub(super) fn storage_kind(&self) -> Result<String> {
        let mut engine = Engine::default();
        let key = self.restore(&mut engine)?;
        crate::semantics::storage_kind(&mut engine, &key)
    }
    pub(crate) fn capture(engine: &Engine, key: &str) -> Result<Self> {
        Self::capture_known(engine, key, &BTreeMap::new())
    }
    pub(crate) fn capture_known(
        engine: &Engine,
        key: &str,
        known: &BTreeMap<String, BaseIdentity>,
    ) -> Result<Self> {
        fn visit(
            engine: &Engine,
            key: &str,
            active: &mut BTreeSet<String>,
            memo: &mut BTreeMap<String, Type>,
            known: &BTreeMap<String, BaseIdentity>,
        ) -> Result<Type> {
            if let Some(value) = memo.get(key) {
                return Ok(value.clone());
            }
            if !active.insert(key.into()) {
                return Err("cyclic static type".into());
            }
            let mut node = engine.node(key)?.as_ref().clone();
            if node.tag == "cube-level" || node.predicate == "cube-roles" {
                let roles = if node.tag == "cube-level" {
                    None
                } else {
                    Some(node.schema.split_terminator('\0').map(|entry| {
                        let role = entry.get(1..).filter(|role| !role.is_empty()).ok_or("invalid cube role")?;
                        let rolled = match entry.as_bytes()[0] {
                            b'0' => false,
                            b'1' => true,
                            _ => return Err("invalid cube level range".into()),
                        };
                        Ok((role.into(), rolled))
                    }).collect::<Result<BTreeMap<_, _>>>()?)
                };
                let value = Type::CubeLevel(roles);
                active.remove(key);
                memo.insert(key.into(), value.clone());
                return Ok(value);
            }
            if node.tag == "cube" {
                if node.schema.len() != node.fields.len() {
                    return Err("invalid cube presence schema".into());
                }
                let roles = node.fields.iter().zip(node.schema.bytes()).map(|(axis, rolled)| {
                    let dtype = visit(engine, &axis.dtype, active, memo, known)?;
                    let rolled = match rolled {
                        b'0' => false,
                        b'1' => true,
                        _ => return Err("invalid cube presence schema".into()),
                    };
                    Ok((axis.name.clone(), CubeAxis { dtype, rolled }))
                }).collect::<Result<BTreeMap<_, _>>>()?;
                let value = Type::Cube(CubeSchema { roles });
                active.remove(key);
                memo.insert(key.into(), value.clone());
                return Ok(value);
            }
            if node.tag == "atom" {
                let identity = known
                    .get(key)
                    .cloned()
                    .map(Ok)
                    .unwrap_or_else(|| BaseIdentity::from_key(key))?;
                let value = Type::Base(identity);
                active.remove(key);
                memo.insert(key.into(), value.clone());
                return Ok(value);
            }
            if node.tag == "refinement"
                && node.predicate.is_empty()
                && node.temporal.is_empty()
                && node.unit.is_empty()
                && node.step.is_none()
            {
                let declaration = super::identity::subset_declaration(key)?;
                let parent = visit(engine, &node.parent, active, memo, known)?;
                let value = Type::OpaqueSubset {
                    declaration,
                    parent: Box::new(parent),
                };
                active.remove(key);
                memo.insert(key.into(), value.clone());
                return Ok(value);
            }
            node.key.clear();
            if node.tag != "atom" {
                node.name.clear();
                node.namespace.clear();
            }
            let atom = node.tag == "atom";
            let mut node = node.try_map_refs(|key, role| {
                if key.is_empty() {
                    Ok(Type::Absent)
                } else if atom && role == "primitive" {
                    Ok(Type::Storage(key))
                } else {
                    visit(engine, &key, active, memo, known)
                }
            })?;
            // Commutative operands have semantic order, independent of a
            // temporary engine's spelling/allocation of their type keys.
            if matches!(node.tag.as_str(), "union" | "intersection") {
                let mut parts = node
                    .parts
                    .into_iter()
                    .map(|p| Ok((crate::storage::canonical_key(&p)?, p)))
                    .collect::<Result<Vec<_>>>()?;
                parts.sort_by(|a, b| a.0.cmp(&b.0));
                node.parts = parts.into_iter().map(|(_, p)| p).collect();
            }
            let value = Type::Set(Box::new(node));
            active.remove(key);
            memo.insert(key.into(), value.clone());
            Ok(value)
        }
        visit(
            engine,
            key,
            &mut BTreeSet::new(),
            &mut BTreeMap::new(),
            known,
        )
    }
    pub(crate) fn hash(&self) -> Result<String> {
        Ok(format!(
            "{:x}",
            Sha256::digest(crate::storage::canonical_key(self)?)
        ))
    }
    /// Reify only into the temporary semantic set engine. The owned type is the
    /// result authority; a native key is never written back into it.
    pub(crate) fn restore(&self, engine: &mut Engine) -> Result<String> {
        for (key, tag) in [("0", "empty"), ("1", "any")] {
            if engine.node(key).is_err() {
                engine.insert(Node::syntax(key.into(), tag))?;
            }
        }
        fn visit(value: &Type, engine: &mut Engine) -> Result<String> {
            match value {
                Type::Absent => Ok(String::new()),
                Type::Storage(kind) => Ok(kind.clone()),
                Type::Base(identity) => {
                    let key = identity.key()?;
                    let mut node = Node::syntax(key.clone(), "atom");
                    node.base_union = true;
                    match identity {
                        BaseIdentity::Builtin(kind) => {
                            node.name = kind.name().into();
                            node.primitive = kind.primitive().into();
                            if matches!(kind, super::identity::BuiltinKind::Unit) {
                                node.singleton = serde_json::json!("unit");
                            }
                        }
                        BaseIdentity::Declared(declaration) => {
                            node.name = declaration.name.clone();
                            node.namespace = declaration.namespace.clone();
                            node.storage = "any".into();
                        }
                    }
                    engine.insert(node)
                }
                Type::OpaqueSubset {
                    declaration,
                    parent,
                } => {
                    let parent_key = visit(parent, engine)?;
                    let mut node = Node::syntax(
                        super::identity::subset_key(declaration, &parent.hash()?)?,
                        "refinement",
                    );
                    node.parent = parent_key;
                    node.base_union = true;
                    engine.insert(node)
                }
                Type::Cube(schema) => {
                    let mut node = Node::syntax(format!("type:{}", value.hash()?), "cube");
                    for (role, axis) in &schema.roles {
                        node.fields.push(crate::sets::Component {
                            name: role.clone(), dtype: visit(&axis.dtype, engine)?, path: Vec::new(),
                        });
                        node.schema.push(if axis.rolled { '1' } else { '0' });
                    }
                    node.base_union = true;
                    engine.insert(node)
                }
                Type::CubeLevel(roles) => {
                    let key = format!("type:{}", value.hash()?);
                    let mut node = if let Some(roles) = roles {
                        let mut node = Node::syntax(key, "refinement");
                        node.parent = visit(&Type::CubeLevel(None), engine)?;
                        node.predicate = "cube-roles".into();
                        for (role, rolled) in roles {
                            node.schema.push(if *rolled { '1' } else { '0' });
                            node.schema.push_str(role);
                            node.schema.push('\0');
                        }
                        node
                    } else {
                        Node::syntax(key, "cube-level")
                    };
                    node.storage = "any".into();
                    node.base_union = true;
                    engine.insert(node)
                }
                Type::Set(node) => {
                    if node.tag == "atom" {
                        return Err("unproven atom in structural type".into());
                    }
                    let mut node = node
                        .as_ref()
                        .clone()
                        .try_map_refs(|child, _| visit(&child, engine))?;
                    // Inclusion and literal construction share the semantic
                    // kernel's canonical fact key, rather than a second name
                    // for the same singleton that its algebra treats as distinct.
                    if node.tag == "literal" {
                        return crate::membership::literal(engine, &node.value, &node.primitive);
                    }
                    node.key = match node.tag.as_str() {
                        "empty" => "0".into(),
                        "any" => "1".into(),
                        _ => format!("type:{}", value.hash()?),
                    };
                    engine.insert(node)
                }
            }
        }
        match self {
            Self::Set(_) | Self::Base(_) | Self::OpaqueSubset { .. } | Self::Cube(_) | Self::CubeLevel(_) => visit(self, engine),
            _ => Err("static result type is not a set".into()),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn number(key: &str) -> Node {
        let mut node = Node::syntax(key.into(), "atom");
        node.name = "Number".into();
        node.primitive = "number".into();
        node
    }
    #[test]
    fn normal_form_and_hash_ignore_native_keys_and_roundtrip_through_another_engine() {
        let mut a = Engine::default();
        let mut b = Engine::default();
        a.insert(number("original-native-key")).unwrap();
        b.insert(number("different-native-key")).unwrap();
        let owned = Type::capture_known(
            &a,
            "original-native-key",
            &BTreeMap::from([(
                "original-native-key".into(),
                BaseIdentity::Builtin(super::super::identity::BuiltinKind::Number),
            )]),
        )
        .unwrap();
        let other = Type::capture_known(
            &b,
            "different-native-key",
            &BTreeMap::from([(
                "different-native-key".into(),
                BaseIdentity::Builtin(super::super::identity::BuiltinKind::Number),
            )]),
        )
        .unwrap();
        assert_eq!(owned.hash().unwrap(), other.hash().unwrap());
        let mut fresh = Engine::default();
        let key = owned.restore(&mut fresh).unwrap();
        assert_eq!(
            Type::capture(&fresh, &key).unwrap().hash().unwrap(),
            owned.hash().unwrap()
        );
        assert_eq!(
            crate::semantics::storage_kind(&mut fresh, &key).unwrap(),
            "number"
        );
    }
    #[test]
    fn an_unknown_atom_is_not_identified_by_its_name_or_carrier() {
        let mut engine = Engine::default();
        engine.insert(number("unproven-a-handle")).unwrap();
        assert!(Type::capture(&engine, "unproven-a-handle").is_err());
    }

    #[test]
    fn owned_literal_sets_accept_their_value_and_reject_another_after_restore() {
        use super::super::identity::BuiltinKind;
        let mut source=Engine::default();
        let number=Type::Base(BaseIdentity::Builtin(BuiltinKind::Number)).restore(&mut source).unwrap();
        for value in [serde_json::json!(1),serde_json::json!(2)] {
            let literal=crate::membership::literal(&mut source,&value,&number).unwrap();
            let owned=Type::capture(&source,&literal).unwrap();
            let mut restored=Engine::default();
            let builtins=[BuiltinKind::Number,BuiltinKind::Null,BuiltinKind::Time,BuiltinKind::Duration,BuiltinKind::CalendarDuration].into_iter().map(|kind| {
                (kind.name().to_owned(),Type::Base(BaseIdentity::Builtin(kind)).restore(&mut restored).unwrap())
            }).collect::<BTreeMap<_,_>>();
            let singleton=owned.restore(&mut restored).unwrap();
            for (probe,expected) in [(value.clone(),true),(serde_json::json!(3),false)] {
                let request=serde_json::json!({"method":"accepts_literal","left":singleton,"value":probe,"builtins":builtins,"null":builtins["Null"]});
                assert_eq!(crate::membership::analyze(&mut restored,&request).unwrap(),expected,"owned {owned:?}, probe {probe}");
            }
            assert_eq!(Type::capture(&restored,&singleton).unwrap().hash().unwrap(),owned.hash().unwrap());
        }
    }

    #[test]
    fn sdk_number_and_owned_number_have_the_same_proven_base_in_both_directions() {
        let mut engine = Engine::default();
        let key = super::super::identity::construct_fixture(
            &mut engine,
            "nominal-dimension",
            &serde_json::json!({"builtin":"Number","name":"Number","primitive":"number"}),
        )
        .unwrap();
        let owned = Type::capture(&engine, &key).unwrap();
        let restored = owned.restore(&mut engine).unwrap();
        assert_eq!(key, restored);
        assert!(engine.subtype(&key, &restored).unwrap());
        assert!(engine.subtype(&restored, &key).unwrap());
        let mut other = Engine::default();
        let roundtrip = owned.restore(&mut other).unwrap();
        assert_eq!(key, roundtrip);
    }
    #[test]
    fn distinct_declared_bases_with_the_same_carrier_remain_disjoint() {
        let mut engine = Engine::default();
        let a = super::super::identity::construct_fixture(
            &mut engine,
            "nominal-dimension",
            &serde_json::json!({"module":"one","name":"Same","primitive":"number"}),
        )
        .unwrap();
        let b = super::super::identity::construct_fixture(
            &mut engine,
            "nominal-dimension",
            &serde_json::json!({"module":"two","name":"Same","primitive":"number"}),
        )
        .unwrap();
        assert_eq!(
            crate::semantics::storage_kind(&mut engine, &a).unwrap(),
            "number"
        );
        assert_eq!(
            crate::semantics::storage_kind(&mut engine, &b).unwrap(),
            "number"
        );
        let ta = Type::capture(&engine, &a).unwrap();
        let tb = Type::capture(&engine, &b).unwrap();
        assert_ne!(ta.hash().unwrap(), tb.hash().unwrap());
        let mut restored = Engine::default();
        let a = ta.restore(&mut restored).unwrap();
        let b = tb.restore(&mut restored).unwrap();
        assert!(restored.disjoint(&a, &b).unwrap());
    }
    #[test]
    fn structural_refinement_names_do_not_change_identity_and_unions_restore_structurally() {
        let mut engine = Engine::default();
        let number = super::super::identity::construct_fixture(
            &mut engine,
            "nominal-dimension",
            &serde_json::json!({"builtin":"Number","name":"Number"}),
        )
        .unwrap();
        let string = super::super::identity::construct_fixture(
            &mut engine,
            "nominal-dimension",
            &serde_json::json!({"builtin":"String","name":"String"}),
        )
        .unwrap();
        let a=super::super::identity::construct_fixture(&mut engine,"refinement",&serde_json::json!({"module":"one","name":"First","parent":number,"predicate":"integer"})).unwrap();
        let b=super::super::identity::construct_fixture(&mut engine,"refinement",&serde_json::json!({"module":"two","name":"Second","parent":number,"predicate":"integer"})).unwrap();
        assert_eq!(a, b);
        assert_eq!(
            Type::capture(&engine, &a).unwrap().hash().unwrap(),
            Type::capture(&engine, &b).unwrap().hash().unwrap()
        );
        let union = engine.combine("union", &number, &string).unwrap();
        let own = Type::capture(&engine, &union).unwrap();
        let mut fresh = Engine::default();
        let key = own.restore(&mut fresh).unwrap();
        assert_eq!(fresh.node(&key).unwrap().tag, "union");
        assert_eq!(
            own.hash().unwrap(),
            Type::capture(&fresh, &key).unwrap().hash().unwrap()
        );
    }
}
