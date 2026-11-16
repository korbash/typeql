use super::*;
fn dimension(cells:&mut Cells,dtype:&Type)->CellId {
 let f=CellFormula{operation:"fixture-union-dimension".into(),inputs:vec![],literals:json!(dtype)};
 insert(cells,f,Completed::new(Value::Set{plan:SetPlan::Static(dtype.clone()),source:Some(Source::Nominal{domain:dtype.clone()})},StaticType::Set(dtype.clone())).unwrap())
}
fn union(e:&mut Evaluator,cells:&mut Cells,parts:&[CellId])->CellId {
    let f=CellFormula{operation:"one-of".into(),inputs:parts.iter().cloned().map(CellInput::Cell).collect(),literals:Json::Null};
    let value=evaluate(e,&f,cells);insert(cells,f,value)
}
#[test]
fn union_preserves_disjoint_nominal_facts_and_deduplicates_type_without_new_base() {
    use crate::semantic_plan::identity::{BaseIdentity,NominalDeclKey};
    let (types,a)=setup();let mut e=Evaluator::new(&types).unwrap();let mut cells=Cells::new();
    let b=Type::Base(BaseIdentity::Declared(NominalDeclKey{namespace:"demo".into(),name:"Other".into()}));
    let ai=dimension(&mut cells,&a);let bi=dimension(&mut cells,&b);
    let ab=union(&mut e,&mut cells,&[ai.clone(),bi.clone(),ai.clone()]);
    let ba=union(&mut e,&mut cells,&[bi.clone(),ai.clone()]);
    assert_ne!(ab,ba);assert_eq!(cells[&ab].1.type_hash,cells[&ba].1.type_hash);
    let aa=union(&mut e,&mut cells,&[ai.clone(),ai.clone()]);assert_eq!(cells[&aa].1.type_hash,cells[&ai].1.type_hash);
    let ak=a.restore(&mut e.sets).unwrap();let bk=b.restore(&mut e.sets).unwrap();assert!(e.sets.disjoint(&ak,&bk).unwrap());
    let StaticType::Set(dtype)=cells[&ab].1.r#type.clone() else {panic!("union set")};
    let entry=super::dates::scalar(&mut cells,&ab,&dtype,&types["Number"],json!(1),false);
    let graph=crate::semantic_plan::presentation::graph(&entry,"value","snowflake",|id|Ok(cells[id].clone()),|_,dtype|Ok(serde_json::from_value(json!({"id":0,"tag":"table","name":"facts","table":"fixture.facts","fact_domain":dtype.hash().unwrap(),"identity":"id","schema":[{"name":"id","kind":"number","physical":{"table":"fixture.facts","column":"id"}}]})).unwrap())).unwrap();
    let sql=crate::sql::compile_graph(graph).unwrap()["sql"].as_str().unwrap().to_owned();
    assert!(sql.contains("UNION"),"{sql}");assert!(sql.contains("__typeql_fact_identity"),"{sql}");assert!(sql.contains("fact1")&&sql.contains("fact2"),"{sql}");
    cells[&ab].1.validate_inputs(&cells[&ab].0).unwrap();
}
#[test]
fn variants_validate_nullable_contracts_and_recompute_after_input_substitution() {
    let (types,item)=setup();let mut e=Evaluator::new(&types).unwrap();let mut cells=Cells::new();let rows=dimension(&mut cells,&item);
    let number=types["Number"].clone();let null=types["Null"].clone();
    let nk=number.restore(&mut e.sets).unwrap();let zk=null.restore(&mut e.sets).unwrap();let optional=e.sets.combine("union",&nk,&zk).unwrap();let optional=Type::capture(&e.sets,&optional).unwrap();
    let field=super::dates::scalar(&mut cells,&rows,&item,&optional,json!(1),true);let n=dimension(&mut cells,&number);let z=dimension(&mut cells,&null);
    let f=CellFormula{operation:"variants".into(),inputs:vec![field.clone(),n.clone(),field.clone(),z.clone()].into_iter().map(CellInput::Cell).collect(),literals:json!([["amount"],["amount"]])};
    let good=evaluate(&mut e,&f,&cells);assert!(matches!(good.value,Value::Composition{..}));good.validate_inputs(&f).unwrap();
    let string=dimension(&mut cells,&types["String"]);let mut broken=f.clone();broken.inputs[1]=CellInput::Cell(string);assert!(matches!(evaluate(&mut e,&broken,&cells).value,Value::Error(_)));
    assert_eq!(evaluate(&mut e,&f,&cells).type_hash,good.type_hash);
}

#[test]
fn metric_union_uses_defined_input_facts_and_keeps_falsy_values() {
 let (types,item)=setup();let mut e=Evaluator::new(&types).unwrap();let mut cells=Cells::new();let rows=dimension(&mut cells,&item);
 for (name,value) in [("Bool",json!(false)),("Number",json!(0)),("String",json!(""))] {
  let metric=super::dates::scalar(&mut cells,&rows,&item,&types[name],value,false);
  let result=union(&mut e,&mut cells,&[metric.clone(),metric]);assert_eq!(cells[&result].1.type_hash,cells[&rows].1.type_hash);
  assert!(matches!(&cells[&result].1.value,Value::Set{source:Some(Source::Union(parts)),..} if parts.iter().all(|part|matches!(part,Source::Filter{..}))));
 }
 let metric=super::dates::scalar(&mut cells,&rows,&item,&types["Null"],Json::Null,true);let result=union(&mut e,&mut cells,&[metric.clone(),metric]);
 let StaticType::Set(dtype)=&cells[&result].1.r#type else {panic!("dimension")};let key=dtype.restore(&mut e.sets).unwrap();assert!(e.sets.is_empty(&key).unwrap());
}
