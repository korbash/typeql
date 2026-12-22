// D.5–7: public declarations exercise the one shared Rust selection path.
const DOMAINS:&str="local ns=tq.namespace('core');ns.A=tq.dimension{key=tq.Integer};ns.B=tq.dimension{key=tq.Integer};ns.C=tq.dimension{key=tq.Integer};local A,B,C=ns.A,ns.B,ns.C;ns.Bot=tq.dimension(A);local Bot=ns.Bot;tq.set_default_namespace(ns);tq.use(ns);";
fn metric_cells(report: &Value, namespace: &str, name: &str) -> Vec<String> {
    report["names"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| {
            row[0] == namespace
                && row[1]
                    .as_str()
                    .is_some_and(|key| key.starts_with(&format!("{name}\0")))
        })
        .map(|row| row[2]["cell"].as_str().unwrap().to_owned())
        .collect()
}
fn read_metric(model: &Model, report: &Value, namespace: &str, name: &str) -> Value {
    model.rpc(
        "typeql/inspect",
        json!({"cell":metric(report,namespace,name)}),
    )
}
fn selected_read(model: &Model, report: &Value, name: &str) -> Value {
    let publication = read_metric(model, report, "out", name);
    model.rpc(
        "typeql/inspect",
        json!({"cell":publication["formula"]["inputs"][1]["Cell"]}),
    )
}
#[test]
fn d5_registration_requires_disjoint_domains_even_without_readers() {
    let source =
        format!("{DOMAINS}A:declare('value',tq.Number);B:declare('value',tq.String);return true");
    let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(metric_cells(&report, "core", "value").len(), 2);
    for declarations in [
        "A:declare('value',tq.Number);Bot:declare('value',tq.Number)",
        "Bot.value=1;A.value=1",
        "ns.Both=A|B;A.value=1;ns.Both.value=2",
    ] {
        let source = format!("{DOMAINS}{declarations};return true");
        let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
        assert!(
            has_error(
                &report,
                "incompatible metric domains core.value: nested domains are not proved disjoint"
            ),
            "{report}"
        );
    }
}

#[test]
fn d5_piecewise_metric_reads_a_union_and_reselects_all_branches_after_save() {
    let base = format!(
        "{DOMAINS}
local tables = tq.namespace('tables')
for _,name in ipairs{{'A','B','C'}} do
  local D = ns[name]
  D.native=D.id.key[1]
  local rows = tq.catalog{{schema=D,rows={{{{native=7}}}}}}
  rows.native = D.id.key[1]
  tables[name] = rows
end
ns.Both=A|B
ns.All=ns.Both|C
A.value=A.native+3
return true"
    );
    let branch = "local n=tq.namespace('core'); local B=n.B:with_namespace(n); B.value=B.native+13; return true";
    let consumer = "
local n=tq.use('core',{only={'value'}})
local out=tq.use('out')
n.Both:with_namespace(out).adjusted=n.Both.value+1
return n.Both";
    let partial = "local n=tq.use('core',{only={'value'}});return n.All";
    let model = Model::new(&[
        ("demo/base.lua", &base),
        ("demo/branch.lua", branch),
        ("demo/model.lua", consumer),
        ("demo/partial.lua", partial),
    ]);
    let first = model.rebuild();
    assert_errors(&first, &[]);
    let check = |file: &str, expected: Value, full: bool| {
        let inspect = display(&model, file);
        for column in inspect["columns"].as_array().unwrap() {
            assert_eq!(column["nullable"], !full, "{inspect}");
            assert_eq!(
                column["applicability"],
                if full || column["name"] == "adjusted" {
                    "full"
                } else {
                    "partial"
                }
            );
        }
        let query = aggregate_sql(&model, file);
        let fixture = json!({"tables":[],"queries":[{
            "name":"selected","sql":query["sql"],"parameters":query["parameters"],
            "expected":expected
        }]});
        assert_eq!(sql_execution::check(&fixture, false), 1);
    };
    let both = json!([{"value":10,"adjusted":11},{"value":20,"adjusted":21}]);
    check("demo/model.lua", both.clone(), true);
    check(
        "demo/partial.lua",
        json!([{"value":10},{"value":20},{"value":null}]),
        false,
    );
    let missing = model.save("demo/branch.lua", "return true");
    assert_errors(&missing, &[]);
    check(
        "demo/model.lua",
        json!([{"value":10,"adjusted":11},{"value":null,"adjusted":null}]),
        false,
    );
    let restored = model.save("demo/branch.lua", branch);
    assert_errors(&restored, &[]);
    assert_eq!(
        metric(&first, "out", "adjusted"),
        metric(&restored, "out", "adjusted")
    );
    check("demo/model.lua", both, true);
    assert_eq!(module_executions(&model.0, "demo.model"), 1);
}
#[test]
fn d5_piecewise_metric_joins_different_result_types_without_adding_null() {
    let source = format!("{DOMAINS}
A:declare('value',tq.Number)
B:declare('value',tq.String)
ns.Both = A|B
ns.Both:with_namespace(tq.namespace('out')).result=ns.Both.value
return true");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    let result = read_metric(&model, &report, "out", "result");
    let union = &result["result"]["type"]["Metric"]["result"]["Set"];
    assert_eq!(union["tag"], "union", "{result}");
    let parts = union["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 2);
    for kind in ["Number", "String"] {
        assert!(parts.contains(&json!({"Base":{"Builtin":kind}})), "{result}");
    }
}

#[test]
fn d5_piecewise_filter_branches_preserve_null_values_and_outside_rows() {
    let source = r#"
local n=tq.use('sample')
tq.set_default_namespace(n)
n.Row=tq.dimension{key=tq.Integer}
local Row=n.Row
Row.k=Row.id.key[1]
Row:declare('amount',tq.Integer | nil)
local rows=tq.catalog{schema=Row,rows={{k=1,amount=10},{k=2},{k=3,amount=30},{k=4,amount=40}}}
rows.k=Row.id.key[1]
rows.amount=Row.amount
tq.namespace('tables').Rows=rows
n.Left=Row:filter(Row.k:lt(3))
n.Right=Row:filter(Row.k:eq(3))
n.Left.value=n.Left.amount
n.Right.value=n.Right.amount+1
return true
"#;
    let model = Model::new(&[
        ("demo/base.lua", source),
        (
            "demo/model.lua",
            "local n=tq.use('sample',{only={'k','value'}}); return n.Row",
        ),
    ]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({"tables":[],"queries":[{
        "name":"selected","sql":query["sql"],"parameters":query["parameters"],
        "expected":[{"k":1,"value":10},{"k":2,"value":null},{"k":3,"value":31},{"k":4,"value":null}]
    }]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
    for overlapping in [
        source.replace("k:lt(3)", "k:lte(3)"),
        source.replace("k:eq(3)", "amount:eq(3)"),
        source.replace("k:eq(3)", "k:eq(2)"),
    ] {
        let report = model.save("demo/base.lua", &overlapping);
        assert!(messages(&report["errors"]).any(|message|
            message.starts_with("incompatible metric domains sample.value:")), "{report}");
    }
}

#[test]
fn d5_history_projections_reuse_existing_roles_but_new_nested_definitions_fail() {
    let source = r#"
local n=tq.use('sample')
tq.set_default_namespace(n)
local revision=tq.history{id=tq.Integer, revision=tq.Integer}
local first=revision(1)
first:declare('amount',tq.Integer)
n.Past=tq.one_of{first,revision('deleted')}
n.Keys=n.Past.key:image()
n.Current=n.Past:current()
n.Current.amount_copy=n.Current.amount
return true
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let nested = source.replace("return true", "n.Keys.amount_copy=1; return true");
    let report = model.save("demo/model.lua", &nested);
    assert!(has_error(
        &report,
        "incompatible metric domains sample.amount_copy: nested domains are not proved disjoint"
    ), "{}", report["errors"]);
    assert_errors(&model.save("demo/model.lua", source), &[]);
}

#[test]
fn d5_a_history_field_and_its_projection_are_one_function_on_every_receiver() {
    // `amount` is declared on two branches and projected onto the history.
    // All three are visible in this file. They never compete: a branch
    // reads its own declaration and the history reads the projection.
    let source = r#"
local n=tq.use('sample')
tq.set_default_namespace(n)
local revision=tq.history{id=tq.Integer, revision=tq.Integer}
local first,second=revision(1),revision(2)
first:declare('amount',tq.Integer)
second:declare('amount',tq.Integer|nil)
second:declare('note',tq.String)
n.Past=tq.one_of{first,second,revision('deleted')}
n.First,n.Second=first,second
local out=tq.namespace('out')
n.First:with_namespace(out).on_first=n.First.amount
n.Second:with_namespace(out).on_second=n.Second.amount
n.Past:with_namespace(out).on_history=n.Past.amount
n.Past:with_namespace(out).note=n.Past.note
return true
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    let nullable = |name| {
        read_metric(&model, &report, "out", name)["result"]["value"]["Metric"]["properties"]
            ["nullable"]
            .clone()
    };
    // A deleted state has no payload, and the first branch has no note.
    assert_eq!(
        ["on_first", "on_second", "on_history", "note"].map(nullable),
        [json!(false), json!(true), json!(true), json!(true)]
    );
    let branch_fields = metric_cells(&report, "sample", "amount");
    for (name, declared) in [("on_first", true), ("on_second", true), ("on_history", false)] {
        let read = selected_read(&model, &report, name);
        let selected = read["formula"]["inputs"][1]["Cell"].as_str().unwrap();
        let operation = &model.rpc("typeql/inspect", json!({"cell":selected}))["formula"]["operation"];
        assert_eq!(operation == "source-field", declared, "{name} reads {operation}");
        assert!(!declared || branch_fields.iter().any(|cell| cell == selected));
    }

    // A formula of the author on the same branch is another function.
    let competing = source.replace(
        "local out=",
        "n.First:with_namespace(tq.use('other')).amount=5\nlocal out=",
    );
    let report = Model::new(&[("demo/model.lua", &competing)]).rebuild();
    assert_errors(&report, &["ambiguous metric amount"; 2]);
    let lines = report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| error["line"].as_u64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(lines, [13, 15], "the reads on the first branch and on the history");
}

#[test]
fn d5_carriers_of_one_history_property_register_and_read_however_their_domains_lie() {
    // One namespace holds `amount` on three branches and on three histories
    // of the family: nested (Early in All, a branch in each) and overlapping
    // without nesting (Early and Late share the second branch).
    let source = r#"
local n=tq.use('sample')
tq.set_default_namespace(n)
local revision=tq.history{id=tq.Integer, revision=tq.Integer}
local first,second,third,deleted=revision(1),revision(2),revision(3),revision('deleted')
for _,branch in ipairs{first,second,third} do branch:declare('amount',tq.Integer) end
n.Early=tq.one_of{first,second,deleted}
n.Late=tq.one_of{second,third,deleted}
n.All=tq.one_of{first,second,third,deleted}
n.Second=second
local out=tq.namespace('out')
n.All:with_namespace(out).on_all=n.All.amount
n.Early:with_namespace(out).on_early=n.Early.amount
n.Late:with_namespace(out).on_late=n.Late.amount
n.Second:with_namespace(out).on_second=n.Second.amount
return true
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    let selected = |name| {
        let read = selected_read(&model, &report, name);
        let cell = read["formula"]["inputs"][1]["Cell"].as_str().unwrap().to_owned();
        let operation = model.rpc("typeql/inspect", json!({"cell":cell}))["formula"]["operation"].clone();
        (cell, operation)
    };
    // Every receiver is covered by a carrier of its own: no read is piecewise.
    let cells = ["on_all", "on_early", "on_late", "on_second"].map(selected);
    for (index, (cell, operation)) in cells.iter().enumerate() {
        assert_eq!(operation == "source-field", index == 3, "{operation}");
        assert!(cells.iter().filter(|(other, _)| other == cell).count() == 1);
    }

    // Without a carrier covering the receiver the widest ones read it
    // together, although Early and Late overlap on the second branch.
    let union = source.replace("n.All=tq.one_of{first,second,third,deleted}", "n.All=n.Early|n.Late");
    let model = Model::new(&[("demo/model.lua", &union)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    let read = selected_read(&model, &report, "on_all");
    assert_eq!(read["formula"]["operation"], "piecewise-member", "{read}");
    assert_eq!(
        read["result"]["value"]["Metric"]["properties"]["nullable"],
        json!(true),
        "a deleted state has no payload"
    );

    // A formula of the author is another function wherever it overlaps.
    let competing = source.replace(
        "local out=",
        "n.Second:with_namespace(tq.use('other')).amount=5\nlocal out=",
    );
    let report = Model::new(&[("demo/model.lua", &competing)]).rebuild();
    assert_errors(&report, &["ambiguous metric amount"; 4]);
}

#[test]
fn d5_same_named_properties_of_one_branch_from_two_namespaces_are_two_functions() {
    let source = r#"
local revision=tq.history{id=tq.Integer, revision=tq.Integer}
local a,b=tq.use('a'),tq.use('b')
tq.set_default_namespace(a)
a.Past=tq.one_of{revision(2),revision('deleted')}
a.First=revision(1)
a.First:with_namespace(a):declare('amount',tq.Integer)
a.First:with_namespace(b):declare('amount',tq.String)
local out=tq.namespace('out')
a.First:with_namespace(out).x=a.First.amount
return true
"#;
    // Both declarations have the same domain. Neither is preferred.
    let report = Model::new(&[("demo/model.lua", source)]).rebuild();
    assert_errors(&report, &["ambiguous metric amount"]);
    assert_eq!(report["errors"][0]["line"], 10);

    let chosen = source.replace("=a.First.amount", "=a.First:with_namespace(b).amount");
    assert_ne!(chosen, source);
    let model = Model::new(&[("demo/model.lua", &chosen)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    assert_eq!(
        vec![selected_read(&model, &report, "x")["formula"]["inputs"][1]["Cell"]
            .as_str()
            .unwrap()
            .to_owned()],
        metric_cells(&report, "b", "amount")
    );
}

#[test]
fn d5_unproved_disjointness_is_ambiguous_only_on_an_unqualified_read_that_may_reach_both() {
    let base = format!("{EXACT_DOMAINS}local first = tq.namespace('first')\nlocal second = tq.namespace('second')\nEmail:with_namespace(first).value = 1\nPhone:with_namespace(second).value = 'two'\ntq.use(first)\ntq.use(second)\nlocal out = tq.namespace('out')\n");
    // Importing both namespaces is not an error, and a qualified read names
    // its function whatever else is visible.
    let qualified = format!("{base}User:with_namespace(out).one = User:with_namespace(first).value\nUser:with_namespace(out).two = User:with_namespace(second).value\nreturn true");
    let model = Model::new(&[("demo/model.lua", &qualified)]);
    let clean = model.rebuild();
    assert_errors(&clean, &[]);
    let chosen = |model: &Model, report: &Value, name: &str| {
        selected_read(model, report, name)["formula"]["inputs"][1]["Cell"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(
        vec![chosen(&model, &clean, "one")],
        metric_cells(&clean, "first", "value")
    );
    assert_eq!(
        vec![chosen(&model, &clean, "two")],
        metric_cells(&clean, "second", "value")
    );

    // A user may have both an email and a phone. Nothing proves otherwise,
    // although both receivers below are covered by exactly one definition.
    let unqualified = format!("{base}User:with_namespace(out).any = User.value\nEmail:with_namespace(out).mail = Email.value\nreturn true");
    assert_errors(
        &Model::new(&[("demo/model.lua", &unqualified)]).rebuild(),
        &["ambiguous metric value"; 2],
    );

    // Narrowing the receiver to users without a phone leaves one applicable
    // definition. It is the same function cell as the qualified read's.
    let narrowed = format!("{base}core.NoPhone = User:filter(User.phone:is())\ncore.NoPhone:with_namespace(out).only = core.NoPhone.value\nUser:with_namespace(out).one = User:with_namespace(first).value\nreturn true");
    let model = Model::new(&[("demo/model.lua", &narrowed)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    assert_eq!(
        chosen(&model, &report, "only"),
        chosen(&model, &report, "one")
    );
    assert_eq!(
        vec![chosen(&model, &report, "only")],
        metric_cells(&report, "first", "value")
    );
}

#[test]
fn d5_one_visible_name_on_disjoint_domains_is_one_function_whatever_its_origin() {
    // The file scope decides, not the declared spelling or the namespace:
    // two renamed metrics and two namespaces both give one function.
    let source = format!(
        "{DOMAINS}A.left=1; B.right='two'; ns.Both=A|B;
A:with_namespace(tq.namespace('first')).label=1
B:with_namespace(tq.namespace('second')).label='two'
return true"
    );
    let consumer = "
local n=tq.use('core',{rename={left='value',right='value'}})
tq.use('first')
tq.use('second')
local out=n.Both:with_namespace(tq.namespace('out'))
out.answer=n.Both.value
out.label=n.Both.label
return true";
    let model = Model::new(&[("demo/base.lua", &source), ("demo/model.lua", consumer)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    for name in ["answer", "label"] {
        let read = selected_read(&model, &report, name);
        assert_eq!(
            read["formula"]["inputs"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|input| input.get("Cell").is_some())
                .count(),
            4,
            "the receiver, both branches and the scope: {read}"
        );
        let result = &read_metric(&model, &report, "out", name)["result"];
        let parts = result["type"]["Metric"]["result"]["Set"]["parts"]
            .as_array()
            .unwrap_or_else(|| panic!("the branch types join into a union: {result}"));
        assert_eq!(parts.len(), 2, "{result}");
        assert_eq!(result["value"]["Metric"]["properties"]["nullable"], false);
    }
}

#[test]
fn d9_same_name_metrics_on_disjoint_domains_preserve_bindings_and_nullability() {
    let source = format!(
        "{DOMAINS}
A:declare('value',B)
B:declare('value',A)
ns.Outside=A|C
local Outside=ns.Outside
local out=tq.namespace('out')
Outside:with_namespace(out).selected=Outside.value
return Outside"
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let published = metric_cells(&report, "core", "value");
    assert_eq!(published.len(), 2);

    let inspect = |name| {
        let output = model.command(&["inspect", name, "--json"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let nominal = |name| json!({"Base":{"Declared":{"namespace":"core","name":name}}});
    let exact = [("core.A", "B"), ("core.B", "A")].map(|(receiver, result)| {
        let inspection = inspect(receiver);
        assert_eq!(column_names(&inspection), ["value"]);
        let column = &inspection["columns"][0];
        assert_eq!(column["value"]["type"], nominal(result));
        assert_eq!(column["applicability"], "full");
        assert_eq!(column["nullable"], false);
        let declaration = column["binding"]["cell"].as_str().unwrap().to_owned();
        assert!(published.contains(&declaration));
        declaration
    });
    assert_ne!(exact[0], exact[1]);
    assert_eq!(column_names(&inspect("core.C")), ["id"]);

    let outside = display(&model, "demo/model.lua");
    assert_eq!(column_names(&outside), ["value"]);
    assert_eq!(outside["columns"][0]["binding"]["cell"], exact[0]);
    assert_eq!(outside["columns"][0]["applicability"], "partial");
    assert_eq!(outside["columns"][0]["nullable"], true);
    let selected = read_metric(&model, &report, "out", "selected");
    let dtype = &selected["result"]["type"]["Metric"]["result"]["Set"];
    assert_eq!(dtype["tag"], "union", "{selected}");
    let parts = dtype["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 2);
    assert!(parts.contains(&nominal("B")));
    assert!(parts.contains(&json!({"Base":{"Builtin":"Null"}})));
}
#[test]
fn d5_equal_domains_written_differently_repeat_the_exact_key() {
    for domains in [("A|B", "B|A|A"), ("A|B", "A|(B|A)")] {
        let source = format!(
            "{DOMAINS}ns.X={};ns.Y={};ns.X.value=1;ns.Y.value='text';return true",
            domains.0, domains.1
        );
        let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
        assert!(
            has_error(&report, "duplicate export core.value"),
            "{report}"
        );
        assert_eq!(
            metric_cells(&report, "core", "value").len(),
            1,
            "equal semantic domains are one key"
        );
        assert!(
            report["errors"]
                .as_array()
                .unwrap()
                .iter()
                .any(|error| error["related"]
                    .as_array()
                    .is_some_and(|places| places.len() >= 2)),
            "{}",
            report["errors"]
        );
    }
}
#[test]
fn d5_crossing_and_unknown_domains_fail_registration_even_when_hidden() {
    for (declarations, reason) in [
  ("ns.X=A|B;ns.Y=B|C;ns.X.value=1;ns.Y.value='text'", "overlap without nesting"),
  ("ns.X=tq.dimension(A);ns.Y=tq.dimension(A);ns.X:declare('value',tq.Number);ns.Y:declare('value',tq.String)", "compatibility is not proved"),
 ] {
 let source=format!("{DOMAINS}{declarations};tq.use(ns,{{hide={{'value'}}}});return true");
 let report=Model::new(&[("demo/model.lua",&source)]).rebuild();assert!(has_error(&report, &format!("incompatible metric domains core.value: {reason}")),"{report}");
 assert!(report["errors"].as_array().unwrap().iter().any(|error|error["related"].as_array().is_some_and(|places|places.len()>=2)),"{report}");
 }
}
#[test]
fn d5_coverage_and_nesting_give_no_priority_and_partial_application_is_nullable() {
    // `value` on A and on its subset Bot are two functions applicable to a
    // bot. Full coverage does not pick the first on A, the narrower domain
    // does not pick the second on Bot, and the union A|B inherits the tie.
    let source=format!("{DOMAINS}A.value=10;local bots=tq.use('bots');Bot:with_namespace(bots).value='bot';B:with_namespace(tq.use('other')).value=false;local out=tq.namespace('out');
A:with_namespace(out).wide=A.value
Bot:with_namespace(out).narrow=Bot.value
ns.Union=A|B;ns.Union:with_namespace(out).union=ns.Union.value
B:with_namespace(out).single=B.value
A:with_namespace(out).chosen=A:with_namespace(ns).value
Bot:with_namespace(out).chosen_bot=Bot:with_namespace(bots).value
return true");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    crate::diagnostic_messages::assert_errors(&report, &["ambiguous metric value"; 3]);
    let lines = report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| error["line"].as_u64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(lines, [2, 3, 4], "each unqualified read fails at its own line");
    for error in report["errors"].as_array().unwrap() {
        let places = error["related"].as_array().unwrap();
        for name in ["core.value", "bots.value"] {
            assert!(
                places.iter().any(|place| place["name"] == name),
                "missing declaration site {name}: {error}"
            );
        }
    }
    // A receiver that only one definition can apply to, and a qualified
    // read, are not affected by the other visible definitions.
    let returns = |name| {
        read_metric(&model, &report, "out", name)["result"]["type"]["Metric"]["result"].clone()
    };
    assert_eq!(returns("single"), json!({"Base":{"Builtin":"Bool"}}));
    assert_eq!(returns("chosen_bot"), json!({"Base":{"Builtin":"String"}}));
    let chosen = selected_read(&model, &report, "chosen");
    let broad = model.rpc(
        "typeql/inspect",
        json!({"cell":chosen["formula"]["inputs"][1]["Cell"]}),
    );
    assert_eq!(
        broad["result"]["type"]["Metric"]["domain"],
        json!({"Base":{"Declared":{"namespace":"core","name":"A"}}})
    );
    let partial=format!("{DOMAINS}Bot.value='bot';local out=tq.namespace('out');A:with_namespace(out).partial=A.value;return true");
    let model = Model::new(&[("demo/model.lua", &partial)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(
        read_metric(&model, &report, "out", "partial")["result"]["value"]["Metric"]["properties"]
            ["nullable"],
        true
    );
}
#[test]
fn d5_null_does_not_fall_back_and_namespaces_have_no_priority() {
    // The function is fixed in the expression. Its null is the answer for a
    // bot, although another visible function has a value for the same fact.
    let source=format!("{DOMAINS}A.value=7;local bots=tq.use('bots');Bot:with_namespace(bots).value=nil;local out=tq.namespace('out');Bot:with_namespace(out).chosen=Bot:with_namespace(bots).value;return true");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let chosen = selected_read(&model, &report, "chosen");
    let selected = model.rpc(
        "typeql/inspect",
        json!({"cell":chosen["formula"]["inputs"][1]["Cell"]}),
    );
    assert_eq!(
        selected["result"]["value"]["Metric"]["properties"]["nullable"], true,
        "{selected}"
    );
    for imports in [
        "tq.use('left');tq.use('right')",
        "tq.use('right');tq.use('left')",
    ] {
        let source=format!("{DOMAINS}local left=tq.namespace('left');local right=tq.namespace('right');A:with_namespace(left).value=1;A:with_namespace(right).value=2;{imports};local value='Lua local cannot rank metrics';local out=tq.namespace('out');A:with_namespace(out).answer=A.value;return true");
        let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
        crate::diagnostic_messages::assert_errors(&report, &["ambiguous metric value"]);
        let places = report["errors"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|error| error["related"].as_array().into_iter().flatten())
            .collect::<Vec<_>>();
        for name in ["left.value", "right.value", "tq.use(left)", "tq.use(right)"] {
            assert!(
                places.iter().any(|place| place["name"] == name),
                "missing declaration/import site {name}: {}",
                report["errors"]
            );
        }
    }
}
#[test]
fn d5_import_diagnostic_sites_move_and_reopen_without_changing_scope_identity() {
    let source=format!("{DOMAINS}\nlocal left=tq.namespace('left')\nlocal right=tq.namespace('right')\nA:with_namespace(left).value=1\nA:with_namespace(right).value=2\ntq.use(left)\ntq.use(right)\nlocal out=tq.namespace('out')\nA:with_namespace(out).answer=A.value\nreturn true\n");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let check = |report: &Value, shift: u64| {
        crate::diagnostic_messages::assert_errors(report, &["ambiguous metric value"]);
        let places = report["errors"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|error| error["related"].as_array().into_iter().flatten())
            .collect::<Vec<_>>();
        for (name, marker) in [
            ("left.value", "A:with_namespace(left).value"),
            ("right.value", "A:with_namespace(right).value"),
            ("tq.use(left)", "tq.use(left)"),
            ("tq.use(right)", "tq.use(right)"),
        ] {
            let line = source
                .lines()
                .position(|line| line.starts_with(marker))
                .unwrap() as u64
                + 1
                + shift;
            assert!(
                places
                    .iter()
                    .any(|place| place["name"] == name && place["line"] == line),
                "missing current site {name}:{line}: {}",
                report["errors"]
            );
        }
    };
    let scope = |report: &Value| {
        report["names"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row[0]["kind"] == "file_scope")
            .unwrap()[2]["cell"]
            .clone()
    };
    let first = model.rebuild();
    check(&first, 0);
    let moved = model.save("demo/model.lua", &format!("\n\n{source}"));
    check(&moved, 2);
    assert_eq!(scope(&first), scope(&moved));
    assert_eq!(moved["attempt"]["new_cells"], 0);
    assert!(model.command(&["owner", "stop"]).status.success());
    let reopened = model.rebuild();
    check(&reopened, 2);
    assert_eq!(scope(&first), scope(&reopened));
}
#[test]
fn d6_new_domain_candidate_becomes_ambiguous_and_disappearance_repairs_without_consumer_lua() {
    let base = format!(
        "{DOMAINS}
local extra=tq.namespace('extra')
A:with_namespace(extra).value=1

local data=tq.catalog{{schema=Bot,rows={{{{id=7}}}}}}
data.id=Bot.id.key[1]
tq.namespace('tables').BOTS=data
return true"
    );
    let empty = "return true";
    let narrow="local core=tq.namespace('core');local extra=tq.namespace('bots');core.Bot:with_namespace(extra).value='bot';return true";
    let consumer="local core=tq.namespace('core');tq.use('extra');tq.use('bots');local out=tq.namespace('out');core.Bot:with_namespace(out).chosen=core.Bot.value;return core.Bot:with_namespace(out)";
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/base.lua", &base),
        ("demo/extra.lua", empty),
        ("demo/consumer.lua", consumer),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{first}");
    let before = selected_read(&model, &first, "chosen");
    assert!(
        before["formula"]["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|input| input["Name"]
                == json!({
                    "kind": "metric_family", "value": {"namespace": "extra", "name": "value"}
                })),
        "missing exact name-family subscription: {before}"
    );
    // The initial cold build has exactly the files left by the later deletion.
    // Read the actual saved consumer at each step, including while the narrow
    // declaration is selected, so stale answers cannot match by accident.
    let snapshot = |provider: &str, expected: Value| {
        let params = json!({
            "textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join("demo/consumer.lua"))},
            "position":{"line":0,"character":consumer.rfind("value").unwrap() + 2}
        });
        let definition = model.rpc("textDocument/definition", params.clone());
        assert_eq!(
            definition["uri"],
            typeql_lsp::platform::file_uri(&model.0.join(provider)),
            "{definition}"
        );
        let hover = model.rpc("textDocument/hover", params.clone());
        let file = provider.strip_prefix("demo/").unwrap();
        assert!(hover["contents"]["value"].as_str().is_some_and(|s| s.contains(file)), "{hover}");
        let completion = model.rpc("textDocument/completion", params);
        let item = completion["items"].as_array().unwrap().iter()
            .find(|item| item["label"] == "value")
            .unwrap_or_else(|| panic!("{completion}"));
        assert!(
            item["documentation"]["value"].as_str().is_some_and(|s| s.contains(file)),
            "{item}"
        );
        let query = aggregate_sql(&model, "demo/consumer.lua");
        let fixture = json!({"tables":[],"queries":[{
            "name":"chosen","sql":query["sql"],"parameters":query["parameters"],
            "expected":[{"chosen":expected}]
        }]});
        assert_eq!(sql_execution::check(&fixture, false), 1);
        json!([definition, hover, item, query["sql"], query["parameters"], query["result_columns"]])
    };
    let cold = snapshot("demo/base.lua", json!(1));
    // A definition on the narrower Bot appears in another imported
    // namespace. The saved read now has two applicable functions: it
    // neither keeps the old one silently nor switches to the new one.
    let added = model.save("demo/extra.lua", narrow);
    assert_errors(&added, &["ambiguous metric value"]);
    assert_eq!(metric_cells(&added, "extra", "value").len(), 1);
    assert_eq!(metric_cells(&added, "bots", "value").len(), 1);
    let selected = selected_read(&model, &added, "chosen");
    let candidates = |read: &Value| {
        let mut cells = metric_cells(&added, "extra", "value");
        cells.extend(metric_cells(&added, "bots", "value"));
        cells.retain(|cell| {
            read["formula"]["inputs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|input| input["Cell"] == cell.as_str())
        });
        cells.len()
    };
    assert_eq!((candidates(&before), candidates(&selected)), (1, 2));
    let removed = model.save("demo/extra.lua", empty);
    assert_eq!(removed["errors"], json!([]), "{removed}");
    assert_eq!(
        metric(&first, "out", "chosen"),
        metric(&removed, "out", "chosen")
    );
    assert_eq!(snapshot("demo/base.lua", json!(1)), cold);
    assert!(model.command(&["owner", "stop"]).status.success());
    let reopened = model.rebuild();
    assert_eq!(reopened["errors"], json!([]), "{reopened}");
    assert_eq!(metric(&reopened, "out", "chosen"), metric(&first, "out", "chosen"));
    assert_eq!(snapshot("demo/base.lua", json!(1)), cold);
    let repaired = model.save("demo/extra.lua", narrow);
    assert_errors(&repaired, &["ambiguous metric value"]);
    assert_eq!(
        metric(&added, "out", "chosen"),
        metric(&repaired, "out", "chosen")
    );
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
    for report in [&added, &removed, &repaired] {
        assert!(
            !report["attempt"]["modules"]
                .as_array()
                .unwrap()
                .iter()
                .any(|module| module == "demo.consumer"),
            "{report}"
        );
    }
}
#[test]
fn d7_hover_completion_definition_and_execution_share_domain_selection() {
    // Two namespaces define `value`. Only the domain of the second one can
    // hold a fact of B, so every consumer resolves the read to it.
    let source="\nlocal ns=tq.namespace('core')\nns.A=tq.dimension{key=tq.Integer}\nns.B=tq.dimension{key=tq.Integer}\ntq.set_default_namespace(ns)\ntq.use(ns)\nns.A.value=10\nns.B:with_namespace(tq.use('bots')).value='bot'\nlocal out=tq.namespace('out')\nns.B:with_namespace(out).chosen=ns.B.value\nreturn true\n";
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let character = source.lines().nth(9).unwrap().rfind("value").unwrap() + 2;
    let params = json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join("demo/model.lua"))},"position":{"line":9,"character":character}});
    let definition = model.rpc("textDocument/definition", params.clone());
    assert_eq!(definition["range"]["start"]["line"], 7, "{definition}");
    let hover = model.rpc("textDocument/hover", params.clone());
    assert!(
        hover["contents"]["value"]
            .as_str()
            .is_some_and(|text| text.contains("String") && text.contains("#L8")),
        "{hover}"
    );
    let completion = model.rpc("textDocument/completion", params);
    assert!(
        completion["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["label"] == "value")),
        "{completion}"
    );
    let selected = selected_read(&model, &report, "chosen");
    let selected_cell = selected["formula"]["inputs"][1]["Cell"].as_str().unwrap();
    let declaration = model.rpc("typeql/inspect", json!({"cell":selected_cell}));
    assert_eq!(
        declaration["result"]["type"],
        read_metric(&model, &report, "out", "chosen")["result"]["type"]
    );
}

#[test]
fn d7_completion_and_display_use_the_observation_of_the_same_metric_only() {
    let source = r#"
local n=tq.namespace("contacts")
tq.use(n)
tq.set_default_namespace(n)
n.User=tq.dimension{key=tq.Integer}
n.User:declare("email",tq.String|nil)
n.User:declare("phone",tq.String|nil)
n.Verified=n.User.email:defined()
local read=n.Verified.email
return n.Verified
"#;
    let file = "demo/model.lua";
    let model = Model::new(&[(file, source)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    let prefix = "local read=n.Verified.";
    let line = source
        .lines()
        .position(|line| line.starts_with(prefix))
        .unwrap();
    let completion = model.rpc(
        "textDocument/completion",
        json!({
            "textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join(file))},
            "position":{"line":line,"character":prefix.len()}
        }),
    );
    let shown = display(&model, file);
    for (name, ty, nullable) in [("email", "String", false), ("phone", "Null | String", true)] {
        let item = completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["label"] == name)
            .unwrap_or_else(|| panic!("missing {name}: {completion}"));
        assert_eq!(item["detail"], format!("{ty} · full · contacts.{name}"));
        let column = shown["columns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|column| column["name"] == name)
            .unwrap();
        assert_eq!(column["binding"]["cell"], metric(&report, "contacts", name));
        assert_eq!(column["type"]["name"], ty);
        assert_eq!(column["nullable"], nullable);
    }
}

#[test]
fn d6_domain_changes_repeat_registration_and_reselect_without_consumer_lua() {
    let base=format!("{DOMAINS}local extra=tq.namespace('extra');ns.Combined=A|B;ns.Combined:with_namespace(extra).value=1;return true");
    let provider="local core=tq.namespace('core');core.Subject=core.C;core.Subject:with_namespace(tq.namespace('extra')).value=2;return true";
    let consumer="local core=tq.namespace('core');tq.use('extra');local out=tq.namespace('out');core.C:with_namespace(out).chosen=core.C.value;return true";
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/base.lua", &base),
        ("demo/extra.lua", provider),
        ("demo/consumer.lua", consumer),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{first}");
    let changed = model.save(
        "demo/extra.lua",
        &provider.replace("core.Subject=core.C", "core.Subject=core.B|core.C"),
    );
    crate::diagnostic_messages::assert_errors(
        &changed,
        &["incompatible metric domains extra.value: overlap without nesting"; 2],
    );
    let repaired = model.save("demo/extra.lua", provider);
    assert_eq!(repaired["errors"], json!([]), "{repaired}");
    assert_eq!(
        metric(&first, "out", "chosen"),
        metric(&repaired, "out", "chosen")
    );
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
}

#[test]
fn d5_aliases_and_repeated_views_of_one_object_do_not_compete() {
    let source=format!("{DOMAINS}A:declare('value',tq.Number);local alias=tq.namespace('alias');A:with_namespace(alias).value=A.value;tq.use(alias);local include=tq.namespace('include');include:include(ns:only{{'value'}});tq.use(include);local out=tq.namespace('out');A:with_namespace(out).chosen=A.value;return true");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    assert!(
        read_metric(&model, &report, "out", "chosen")["result"]["value"]
            .get("Error")
            .is_none()
    );
}
#[test]
fn d6_failed_image_projecting_its_input_name_settles_and_repairs() {
    let provider = r#"
local n = tq.namespace("sensor")
tq.use(n)
tq.set_default_namespace(n)
n.Event = tq.dimension{key=tq.Integer}
local event = n.Event
event:declare("device", tq.Integer)
n.ByDevice = event.device.missing:image{"device"}
"#;
    let reader = r#"
local n = tq.use("sensor")
local out = tq.namespace("out")
n.Event:with_namespace(out).source = n.Event.device
n.ByDevice:with_namespace(out).chosen = n.ByDevice.device
"#;
    let model = Model::new(&[("model.lua", provider), ("reader.lua", reader)]);
    let failed = model.rebuild();
    assert_errors(&failed, &["no metric missing"; 2]);
    let source = metric(&failed, "out", "source");
    let inputs = selected_read(&model, &failed, "source");
    assert!(inputs["formula"]["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|input| {
            input["Name"]
                == json!({
                    "kind": "metric_family", "value": {"namespace": "sensor", "name": "device"}
                })
        }));

    let fixed = provider.replace(".missing", "");
    let repaired = model.save("model.lua", &fixed);
    assert_errors(&repaired, &[]);
    let cold = Model::new(&[("model.lua", &fixed), ("reader.lua", reader)]).rebuild();
    assert_errors(&cold, &[]);
    assert_eq!(metric(&repaired, "out", "source"), source);
    assert_eq!(
        metric(&repaired, "out", "chosen"),
        metric(&cold, "out", "chosen")
    );
    let broken = model.save("model.lua", provider);
    assert_errors(&broken, &["no metric missing"; 2]);
    assert_eq!(
        metric(&broken, "out", "chosen"),
        metric(&failed, "out", "chosen")
    );
    assert_eq!(module_executions(&model.0, "reader"), 1);
}

#[test]
fn d7_failed_image_preserves_ambiguity_and_true_name_cycles() {
    let model = Model::new(&[(
        "model.lua",
        r#"
local n = tq.namespace("sensor")
tq.use(n)
tq.set_default_namespace(n)
n.Event = tq.dimension{key=tq.Integer}
local event = n.Event
event:declare("device", tq.Integer)
local other = tq.use("other")
event:with_namespace(other):declare("device", tq.Integer)
n.ByDevice = event.device:image{"device"}
"#,
    )]);
    assert_errors(&model.rebuild(), &["ambiguous metric device"]);
    let cycle = model.save(
        "model.lua",
        r#"
local n = tq.use("sensor")
tq.set_default_namespace(n)
n.Event = tq.dimension{key=tq.Integer}
n.ByDevice = n.Event.device:image{"device"}
"#,
    );
    assert_errors(
        &cycle,
        &["cyclic metric names: sensor.device -> sensor.device"],
    );
}

#[test]
fn d7_selected_name_cycles_keep_the_original_cause_and_repair_without_consumer_lua() {
    let provider = format!("{DOMAINS}A.x=A.y+1;A.y=A.x+1;return true");
    let consumer="local ns=tq.use('core');ns.A:with_namespace(tq.namespace('out')).dependent=ns.A.x+3;return true";
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/provider.lua", &provider),
        ("demo/consumer.lua", consumer),
    ]);
    let bad = model.rebuild();
    crate::diagnostic_messages::assert_errors(
        &bad,
        &["cyclic metric names: core.x -> core.y -> core.x"; 3],
    );
    let subjects = bad["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["metric"].as_str().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        subjects,
        std::collections::BTreeSet::from(["core.x", "core.y", "out.dependent"])
    );
    let x = read_metric(&model, &bad, "core", "x");
    let dependent = read_metric(&model, &bad, "out", "dependent");
    assert_eq!(
        x["result"]["value"]["Error"]["message"],
        dependent["result"]["value"]["Error"]["message"]
    );
    let fixed = model.save("demo/provider.lua", &provider.replace("A.x=A.y+1", "A.x=1"));
    assert_eq!(fixed["errors"], json!([]), "{}", fixed["errors"]);
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
}
#[test]
fn d6_symbolic_domain_changes_have_the_same_exact_identity_as_a_fresh_build() {
    let provider = format!("{DOMAINS}ns.Subject=tq.dimension(A);return true");
    let consumer="local core=tq.namespace('core');local marker='x';core.Subject:with_namespace(tq.namespace('out')):declare('value',tq.Number);return true";
    let reader="local core=tq.namespace('core');tq.use('out');core.Subject:with_namespace(tq.namespace('results')).dependent=core.Subject.value+1;return true";
    let entry =
        "return true";
    let model = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/provider.lua", &provider),
        ("demo/consumer.lua", consumer),
        ("demo/reader.lua", reader),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{}", first["errors"]);
    let new_source = provider.replace("ns.Subject=tq.dimension(A)", "ns.Subject=tq.dimension(B)");
    let changed = model.save("demo/provider.lua", &new_source);
    assert_eq!(changed["errors"], json!([]), "{}", changed["errors"]);
    let fresh = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/provider.lua", &new_source),
        ("demo/consumer.lua", consumer),
        ("demo/reader.lua", reader),
    ])
    .rebuild();
    assert_eq!(fresh["errors"], json!([]), "{}", fresh["errors"]);
    assert_eq!(
        metric(&changed, "out", "value"),
        metric(&fresh, "out", "value")
    );
    assert_eq!(
        metric(&changed, "results", "dependent"),
        metric(&fresh, "results", "dependent")
    );
    let key = |report: &Value| {
        report["names"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| {
                row[0] == "out"
                    && row[1]
                        .as_str()
                        .is_some_and(|name| name.starts_with("value\0"))
            })
            .unwrap()[1]
            .clone()
    };
    assert_eq!(key(&changed), key(&fresh));
    assert_ne!(key(&first), key(&changed));
    assert_eq!(
        metric_cells(&changed, "out", "value").len(),
        1,
        "the old exact key is retired"
    );
    let info = read_metric(&model, &changed, "out", "value");
    assert_eq!(
        info["refcount"].as_u64(),
        info["users"].as_array().map(|users| users.len() as u64)
    );
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
    let replay = model.save(
        "demo/consumer.lua",
        &consumer.replace("marker='x'", "marker='y'"),
    );
    assert_eq!(replay["errors"], json!([]), "{}", replay["errors"]);
    assert_eq!(
        metric(&replay, "out", "value"),
        metric(&fresh, "out", "value")
    );
    assert_eq!(metric_cells(&replay, "out", "value").len(), 1);
    assert_eq!(module_executions(&model.0, "demo.consumer"), 2);
    let restored = model.save("demo/provider.lua", &provider);
    assert_eq!(restored["errors"], json!([]), "{}", restored["errors"]);
    assert_eq!(
        metric(&restored, "out", "value"),
        metric(&first, "out", "value")
    );
    assert_eq!(key(&restored), key(&first));
    assert_eq!(metric_cells(&restored, "out", "value").len(), 1);
    assert_eq!(module_executions(&model.0, "demo.consumer"), 2);
    let collision_source = provider.replace(
        "ns.Subject=tq.dimension(A)",
        "ns.Subject=B;B:with_namespace(tq.namespace('out')).value=2",
    );
    let collision = model.save("demo/provider.lua", &collision_source);
    // The later publication waits behind the holder, exactly as in a fresh
    // build of the same files (review 8, H).
    let cold = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/provider.lua", &collision_source),
        ("demo/consumer.lua", consumer),
        ("demo/reader.lua", reader),
    ])
    .rebuild();
    crate::diagnostic_messages::assert_errors(&cold, &["duplicate export out.value"]);
    crate::diagnostic_messages::assert_errors(&collision, &["duplicate export out.value"]);
    let fixed = model.save("demo/provider.lua", &provider);
    assert_eq!(fixed["errors"], json!([]), "{}", fixed["errors"]);
    assert_eq!(
        metric(&fixed, "out", "value"),
        metric(&first, "out", "value")
    );
    assert_eq!(
        metric(&fixed, "results", "dependent"),
        metric(&first, "results", "dependent")
    );
    assert_eq!(metric_cells(&fixed, "out", "value").len(), 1);
    assert_eq!(module_executions(&model.0, "demo.reader"), 1);
    assert_eq!(module_executions(&model.0, "demo.consumer"), 2);
}

const EXACT_DOMAINS: &str = r#"

local core = tq.namespace('people')
core.User = tq.dimension{key=tq.Number}
core.Other = tq.dimension{key=tq.Integer}
core.Third = tq.dimension{key=tq.Integer}
local User = core.User
User:with_namespace(core):declare('email', tq.String | nil)
User:with_namespace(core):declare('phone', tq.String | nil)
tq.use(core)
core.EmailDomain = User.email:defined()
core.PhoneDomain = User.phone:defined()
local Email, Phone = core.EmailDomain, core.PhoneDomain
local slots = tq.namespace('slots')
"#;

#[test]
fn d5_inclusion_across_namespaces_needs_an_explicit_choice_and_same_namespace_is_rejected() {
    let provider = format!("{EXACT_DOMAINS}
User:with_namespace(slots).value = 1
Email:with_namespace(tq.namespace('narrow')).value = 2
core.Email = Email
User:with_namespace(core).identifier=User:with_namespace(core).id.key[1]
local data = tq.catalog{{schema = User, rows = {{{{id = 1, email = 'one'}}, {{id = 2, email = 'two'}}}}}}
local declared = User:with_namespace(core)
data.id = declared.id.key[1]
data.email = declared.email
local tables = tq.namespace('people_tables')
tables.PEOPLE = data
User:with_namespace(core:only{{'identifier', 'email'}}):require_storage{{from={{tables.PEOPLE}}}}
return true");
    let reader = r#"

local people = tq.namespace('people')
local out = tq.namespace('out')
local slots = tq.use('slots')
local narrow = tq.use('narrow')
people.User:with_namespace(out).wide = people.User:with_namespace(slots).value
people.Email:with_namespace(out).narrow = people.Email:with_namespace(narrow).value
return true
"#;
    let entry = "  return true";
    // A file that sees one of the two namespaces has one function to show.
    let wide = " tq.use('slots'); tq.use('people',{only={'identifier'}}); return tq.namespace('people').User";
    let narrow = wide
        .replace(".User", ".Email")
        .replace("'slots'", "'narrow'");
    // A file that sees both has two applicable functions on either receiver.
    let both = "\nlocal people = tq.namespace('people')\ntq.use('slots')\ntq.use('narrow')\nlocal out = tq.namespace('both')\npeople.User:with_namespace(out).wide = people.User.value\npeople.Email:with_namespace(out).narrow = people.Email.value\nreturn true\n";
    let ambiguous =
        Model::new(&[("demo/provider.lua", provider.as_str()), ("demo/both.lua", both)]).rebuild();
    assert_errors(&ambiguous, &["ambiguous metric value"; 2]);
    let model = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/provider.lua", &provider),
        ("demo/reader.lua", reader),
        ("demo/wide.lua", wide),
        ("demo/narrow.lua", &narrow),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{first}");
    let check_selection = |report: &Value| {
        let mut selected = Vec::new();
        let mut queries = Vec::new();
        for (file, name, value) in [
            ("demo/wide.lua", "wide", 1),
            ("demo/narrow.lua", "narrow", 2),
        ] {
            let inspect = display(&model, file);
            let column = inspect["columns"]
                .as_array()
                .unwrap()
                .iter()
                .find(|column| column["name"] == "value")
                .unwrap();
            let member = selected_read(&model, report, name);
            assert_eq!(
                member["formula"]["inputs"][1]["Cell"], column["binding"]["cell"],
                "{member}"
            );
            assert_eq!(column["applicability"], "full");
            selected.push(column["binding"]["cell"].as_str().unwrap().to_owned());
            let query = aggregate_sql(&model, file);
            let fixture = json!({"tables":[],"queries":[{"name":name,"sql":query["sql"],"parameters":query["parameters"],
                "expected":[{"identifier":1,"value":value},{"identifier":2,"value":value}]}]});
            assert_eq!(sql_execution::check(&fixture, false), 1);
            queries.push(json!([
                column["binding"]["cell"], query["sql"], query["parameters"], query["result_columns"]
            ]));
        }
        assert_ne!(selected[0], selected[1]);
        let mut both = metric_cells(report, "slots", "value");
        both.extend(metric_cells(report, "narrow", "value"));
        both.sort();
        selected.sort();
        assert_eq!(selected, both);
        queries
    };
    let cold = check_selection(&first);

    let same = provider.replace("tq.namespace('narrow')", "slots");
    let nested = model.save("demo/provider.lua", &same);
    // Both definitions now live in `slots`: the registration is rejected,
    // the qualified read of `slots` has two applicable functions and the
    // namespace `narrow` has none.
    crate::diagnostic_messages::assert_errors(
        &nested,
        &[
            "incompatible metric domains slots.value: nested domains are not proved disjoint",
            "ambiguous metric value",
            "no metric value",
        ],
    );
    let required = same.replace("'email', tq.String | nil", "'email', tq.String");
    let duplicate = model.save("demo/provider.lua", &required);
    // Both domains now have the same canonical key, so the ordinary
    // repeated-publication check rejects the second declaration.
    let errors = duplicate["errors"].as_array().unwrap();
    assert!(
        errors.iter().any(|error| error["message"]
            .as_str()
            .is_some_and(|message| { message == "duplicate export slots.value" })
            && error["related"]
                .as_array()
                .is_some_and(|related| related.len() == 2)),
        "{errors:?}"
    );
    assert_eq!(metric_cells(&duplicate, "slots", "value").len(), 1);
    let restored = model.save("demo/provider.lua", &provider);
    assert_eq!(restored["errors"], json!([]), "{}", restored["errors"]);
    assert_eq!(
        metric_cells(&first, "slots", "value"),
        metric_cells(&restored, "slots", "value")
    );
    assert_eq!(check_selection(&restored), cold);
}

#[test]
fn d5_opaque_predicate_on_same_receiver_cannot_specialize_the_same_name() {
    let source = format!(
        "{EXACT_DOMAINS}
User:with_namespace(core):declare('eligible', tq.Bool)
core.Eligible = User:filter(User.eligible)
local Eligible = core.Eligible
User:with_namespace(slots).value = 1
Eligible:with_namespace(slots).value = 2
tq.use(slots)
User:with_namespace(tq.namespace('out')).wide = User.value
Eligible:with_namespace(tq.namespace('out')).narrow = Eligible.value
return true"
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    // The registration is rejected once, and each read of the name on a
    // receiver that both definitions apply to is ambiguous as well.
    crate::diagnostic_messages::assert_errors(
        &report,
        &[
            "incompatible metric domains slots.value: nested domains are not proved disjoint",
            "ambiguous metric value",
            "ambiguous metric value",
        ],
    );
    assert_eq!(metric_cells(&report, "slots", "value").len(), 2);
}

#[test]
fn d5_exact_filters_with_the_same_type_keep_separate_registrations() {
    let source = format!("{EXACT_DOMAINS}Email:with_namespace(slots).value=1\nPhone:with_namespace(slots).value=2\nreturn true");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    let cells = metric_cells(&report, "slots", "value");
    assert_eq!(cells.len(), 2, "{report}");
    let inspect = |cell: &str| model.rpc("typeql/inspect", json!({"cell":cell}));
    let left = inspect(&cells[0]);
    let right = inspect(&cells[1]);
    assert_eq!(
        left["result"]["type"]["Metric"]["domain"],
        right["result"]["type"]["Metric"]["domain"]
    );
    let key = |cell: &str| {
        report["names"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row[0] == "slots" && row[2]["cell"] == cell)
            .unwrap()[1]
            .as_str()
            .unwrap()
            .split_once('\0')
            .unwrap()
            .1
    };
    assert_ne!(key(&cells[0]), key(&cells[1]));
    let errors = report["errors"].as_array().unwrap();
    assert!(
        errors.iter().any(
            |error| error["message"].as_str().is_some_and(|message| message
                == "incompatible metric domains slots.value: compatibility is not proved")
                && error["related"]
                    .as_array()
                    .is_some_and(|places| places.len() >= 2)
        ),
        "{errors:?}"
    );
    assert!(
        errors.iter().all(|error| error["message"]
            == "incompatible metric domains slots.value: compatibility is not proved"),
        "{errors:?}"
    );
}

#[test]
fn d5_exact_filters_prove_equal_disjoint_nested_and_crossing_domains() {
    for (left, right, error, count) in [
        // Absorption proves equality of two different exact source recipes.
        ("User", "User | Email", "duplicate export slots.value", 2),
        ("Email", "User:filter(User.email:is())", "", 2),
        (
            "Email",
            "tq.one_of{Email, core.Other}",
            "incompatible metric domains slots.value: nested domains are not proved disjoint",
            2,
        ),
        (
            "Email | User | core.Other",
            "Phone | User | core.Third",
            "incompatible metric domains slots.value: overlap without nesting",
            2,
        ),
    ] {
        let source = format!("{EXACT_DOMAINS}core.Left = {left}\ncore.Right = {right}\ncore.Left:with_namespace(slots).value = 1\ncore.Right:with_namespace(slots).value = 2\nreturn true");
        let report = Model::new(&[("demo/model.lua", &source)]).rebuild();
        assert_eq!(
            metric_cells(&report, "slots", "value").len(),
            count,
            "{left}, {right}: {}",
            report["errors"]
        );
        if error.is_empty() {
            assert_eq!(
                report["errors"],
                json!([]),
                "{left}, {right}: {}",
                report["errors"]
            );
        } else {
            assert!(
                has_error(&report, error),
                "{left}, {right}: {}",
                report["errors"]
            );
        }
    }
}

#[test]
fn d6_exact_domain_rekey_revalidates_family_and_keeps_the_consumers_saved() {
    let provider = format!("{EXACT_DOMAINS}core.Subject = core.Other\nEmail:with_namespace(slots).value = 1\nreturn true");
    let consumer = r#"

local core = tq.namespace('people')

core.Subject:with_namespace(tq.namespace('slots')).value = 2
return true
"#;
    let reader = r#"

local core = tq.namespace('people')
tq.use('slots')

core.Subject:with_namespace(tq.namespace('out')).chosen = core.Subject.value
return true
"#;
    let entry =
        "  return true";
    let model = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/provider.lua", &provider),
        ("demo/consumer.lua", consumer),
        ("demo/reader.lua", reader),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{}", first["errors"]);
    let changed_source = provider.replace("core.Subject = core.Other", "core.Subject = Phone");
    let changed = model.save("demo/provider.lua", &changed_source);
    // The reader's receiver is now Phone. A user with a phone may have an
    // email too, so the definition on Email applies to it as well.
    crate::diagnostic_messages::assert_errors(
        &changed,
        &[
            "incompatible metric domains slots.value: compatibility is not proved",
            "incompatible metric domains slots.value: compatibility is not proved",
            "ambiguous metric value",
        ],
    );
    assert_eq!(metric_cells(&changed, "slots", "value").len(), 2);

    let repaired_source = provider.replace(
        "core.Subject = core.Other",
        "core.Subject = User:filter(User.email:is())",
    );
    let repaired = model.save("demo/provider.lua", &repaired_source);
    assert_eq!(repaired["errors"], json!([]), "{}", repaired["errors"]);
    assert!(model.command(&["owner", "stop"]).status.success());
    let reopened = model.rebuild();
    let clean = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/provider.lua", &repaired_source),
        ("demo/consumer.lua", consumer),
        ("demo/reader.lua", reader),
    ])
    .rebuild();
    assert_eq!(clean["errors"], json!([]), "{}", clean["errors"]);
    for report in [&repaired, &reopened] {
        assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
        assert_eq!(
            metric_cells(report, "slots", "value"),
            metric_cells(&clean, "slots", "value")
        );
        assert_eq!(
            metric(report, "out", "chosen"),
            metric(&clean, "out", "chosen")
        );
    }
    assert_ne!(
        metric(&first, "out", "chosen"),
        metric(&repaired, "out", "chosen")
    );
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
    assert_eq!(module_executions(&model.0, "demo.reader"), 1);

    let position = reader
        .lines()
        .position(|line| line.contains("core.Subject.value"))
        .unwrap();
    let column = reader
        .lines()
        .nth(position)
        .unwrap()
        .rfind("value")
        .unwrap()
        + 2;
    let params = json!({"textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join("demo/reader.lua"))},"position":{"line":position,"character":column}});
    let definition = model.rpc("textDocument/definition", params.clone());
    assert_eq!(
        definition["uri"],
        typeql_lsp::platform::file_uri(&model.0.join("demo/consumer.lua")),
        "{definition}"
    );
    let hover = model.rpc("textDocument/hover", params.clone());
    assert!(
        hover["contents"]["value"]
            .as_str()
            .is_some_and(|text| text.contains("consumer.lua")),
        "{hover}"
    );
    let completion = model.rpc("textDocument/completion", params);
    assert!(
        completion["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["label"] == "value")),
        "{completion}"
    );

    let selected = selected_read(&model, &reopened, "chosen");
    let cell = selected["formula"]["inputs"][1]["Cell"].as_str().unwrap();
    let chosen = model.rpc("typeql/inspect", json!({"cell":cell}));
    assert!(chosen["users"]
        .as_array()
        .unwrap()
        .iter()
        .any(|user| user["Name"]["declared_by"] == "demo.consumer"));
    assert_eq!(
        chosen["refcount"].as_u64(),
        chosen["users"].as_array().map(|users| users.len() as u64)
    );

    let collision_source = provider.replace("core.Subject = core.Other", "core.Subject = Email");
    let collision = model.save("demo/provider.lua", &collision_source);
    // The later publication waits behind the holder, exactly as in a fresh
    // build of the same files (review 8, H).
    let cold = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/provider.lua", &collision_source),
        ("demo/consumer.lua", consumer),
        ("demo/reader.lua", reader),
    ])
    .rebuild();
    crate::diagnostic_messages::assert_errors(&cold, &["duplicate export slots.value"]);
    crate::diagnostic_messages::assert_errors(&collision, &["duplicate export slots.value"]);
    let freed_source = collision_source.replace("Email:with_namespace(slots).value = 1\n", "");
    let freed = model.save("demo/provider.lua", &freed_source);
    assert_eq!(freed["errors"], json!([]), "{}", freed["errors"]);
    let key = |report: &Value| {
        report["names"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row[0] == "slots" && row[1].as_str().unwrap().starts_with("value\0"))
            .unwrap()[1]
            .clone()
    };
    let fresh = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/provider.lua", &freed_source),
        ("demo/consumer.lua", consumer),
        ("demo/reader.lua", reader),
    ])
    .rebuild();
    assert_eq!(fresh["errors"], json!([]), "{}", fresh["errors"]);
    assert_eq!(key(&freed), key(&fresh));
    assert_eq!(
        metric_cells(&freed, "slots", "value"),
        metric_cells(&fresh, "slots", "value")
    );
    assert_eq!(
        metric(&freed, "out", "chosen"),
        metric(&fresh, "out", "chosen")
    );
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
    assert_eq!(module_executions(&model.0, "demo.reader"), 1);
}

#[test]
fn d7_qualified_reads_choose_between_nested_exact_filters_and_ignore_unused_imports() {
    let source = format!("{EXACT_DOMAINS}local fallback = tq.namespace('wide')\nUser:with_namespace(fallback).value = 'wide'\nEmail:with_namespace(slots).value = 2\ntq.use(fallback)\ntq.use(slots)\nlocal out = tq.namespace('out')\nUser:with_namespace(out).wide = User:with_namespace(fallback).value\nEmail:with_namespace(out).narrow = Email:with_namespace(slots).value\nreturn true");
    // Without the qualification neither the covering definition on User
    // nor the narrower one on the filter is preferred.
    let unqualified = source
        .replace("User:with_namespace(fallback).value\n", "User.value\n")
        .replace("Email:with_namespace(slots).value\n", "Email.value\n");
    assert_errors(
        &Model::new(&[("demo/model.lua", &unqualified)]).rebuild(),
        &["ambiguous metric value"; 2],
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{}", first["errors"]);
    let winner =
        |report, name| selected_read(&model, report, name)["formula"]["inputs"][1]["Cell"].clone();
    let wide = winner(&first, "wide");
    let narrow = winner(&first, "narrow");
    assert_ne!(wide, narrow);
    let returns = |cell| {
        model.rpc("typeql/inspect", json!({"cell":cell}))["result"]["type"]["Metric"]["result"]
            .clone()
    };
    assert_eq!(returns(wide), json!({"Base":{"Builtin":"String"}}));
    assert_eq!(
        returns(narrow),
        read_metric(&model, &first, "out", "narrow")["result"]["type"]["Metric"]["result"]
    );
    let keys = |report: &Value| {
        report["names"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| {
                row[0] == "slots"
                    && row[1]
                        .as_str()
                        .is_some_and(|name| name.starts_with("value\0"))
            })
            .map(|row| row[1].clone())
            .collect::<Vec<_>>()
    };
    let moved = model.save(
        "demo/model.lua",
        &source.replace("tq.use(core)", "\n\ntq.use(core)\ntq.use('unused')"),
    );
    assert_eq!(moved["errors"], json!([]), "{}", moved["errors"]);
    assert_eq!(keys(&moved), keys(&first));
}

#[test]
fn d5_reexported_exact_families_are_validated_without_readers() {
    let provider = format!("{EXACT_DOMAINS}core.Email = Email\nlocal first = tq.namespace('first')\nlocal second = tq.namespace('second')\nEmail:with_namespace(first).value = 1\ncore.Other:with_namespace(second).value = 2\nreturn true");
    let bridge = r#"

local core = tq.namespace('people')
local first, second = tq.namespace('first'), tq.namespace('second')

local receiving = tq.namespace('receiving')
core.Other:with_namespace(receiving).value = 3
receiving:include(first)
local mirror = tq.namespace('mirror')
mirror:include(first)
mirror:include(first:only{'value'})
mirror:include(second)
return true
"#;
    let entry = " return true";
    let model = Model::new(&[
        ("demo/model.lua", entry),
        ("demo/provider.lua", &provider),
        ("demo/bridge.lua", bridge),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{}", first["errors"]);
    assert!(model.command(&["owner", "stop"]).status.success());

    let changed = model.save(
        "demo/provider.lua",
        &provider.replace(
            "core.Other:with_namespace(second)",
            "Phone:with_namespace(second)",
        ),
    );
    let diagnostic = |report: &Value, message: &str, related: &[&str]| {
        let error = report["errors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|error| {
                error["message"]
                    .as_str()
                    .is_some_and(|actual| actual == message)
            })
            .unwrap_or_else(|| panic!("{message}: {}", report["errors"]));
        assert!(
            error["path"].as_str().unwrap().ends_with("demo/bridge.lua"),
            "{error}"
        );
        let places = error["related"].as_array().unwrap();
        for name in related {
            assert!(
                places.iter().any(|place| place["name"] == *name),
                "missing {name}: {error}"
            );
        }
    };
    diagnostic(
        &changed,
        "incompatible metric domains mirror.value: compatibility is not proved",
        &["first.value", "second.value"],
    );
    assert_eq!(module_executions(&model.0, "demo.bridge"), 1);
    let repaired = model.save("demo/provider.lua", &provider);
    assert_eq!(repaired["errors"], json!([]), "{}", repaired["errors"]);
    assert_eq!(module_executions(&model.0, "demo.bridge"), 1);

    let direct = model.save(
        "demo/bridge.lua",
        &bridge.replace(
            "core.Other:with_namespace(receiving)",
            "core.Email:with_namespace(receiving)",
        ),
    );
    diagnostic(
        &direct,
        "duplicate export receiving.value",
        &["first.value", "receiving.value"],
    );
    let repaired = model.save("demo/bridge.lua", bridge);
    assert_eq!(repaired["errors"], json!([]), "{}", repaired["errors"]);
}

#[test]
fn d5_proven_empty_filters_with_disjoint_upper_types_are_duplicate_domains() {
    let source = r#"

local ns=tq.use('empty')
ns.A=tq.dimension{key=tq.Number}
ns.B=tq.dimension{key=tq.Number}
local A=ns.A:with_namespace(ns)
local B=ns.B:with_namespace(ns)
A:declare('identifier',tq.Number)
B:declare('identifier',tq.Number)
ns.EmptyA=A:filter(A.identifier:is(tq.Bool))
ns.EmptyB=B:filter(B.identifier:is(tq.String))
ns.EmptyA:with_namespace(ns).value=1
ns.EmptyB:with_namespace(ns).value=2
return true
"#;
    let one_empty = source.replace("ns.EmptyB:with_namespace(ns).value", "A.value");
    assert_errors(
        &Model::new(&[("demo/model.lua", &one_empty)]).rebuild(),
        &[],
    );
    let report = Model::new(&[("demo/model.lua", source)]).rebuild();
    assert!(
        has_error(&report, "duplicate export empty.value"),
        "{}",
        report["errors"]
    );
}

#[test]
fn complementary_nullable_comparisons_keep_unioned_domains_disjoint() {
    let source = r#"

local ns = tq.use('bounds')
ns.Rows = tq.dimension{key=tq.Integer}
ns.A = tq.dimension{key=tq.Integer}
ns.B = tq.dimension{key=tq.Integer}
local Rows = ns.Rows:with_namespace(ns)
Rows:declare('left', tq.Number | nil)
Rows:declare('right', tq.Number | nil)
Rows:declare('pick', tq.String | nil)
local Low = Rows:filter(Rows.left:lt(Rows.right))
local High = Rows:filter(Rows.left:gte(Rows.right))
ns.Low = Low
ns.High = High
ns.Low:with_namespace(ns).direct = 1
ns.High:with_namespace(ns).direct = 2
ns.Left = tq.one_of{Low, ns.A}
ns.Right = tq.one_of{High, ns.B}
ns.Left:with_namespace(ns).combined = 1
ns.Right:with_namespace(ns).combined = 2
ns.NestedHigh = Rows:filter(Rows.pick:is()):filter(Rows.left:gte(Rows.right))
ns.Low:with_namespace(ns).nested = 1
ns.NestedHigh:with_namespace(ns).nested = 2
ns.Equal = Rows:filter(Rows.left:eq(7))
ns.NotEqual = Rows:filter(Rows.pick:is()):filter(Rows.left:ne(7))
ns.Equal:with_namespace(ns).literal = 1
ns.NotEqual:with_namespace(ns).literal = 2
ns.Absent = Rows:filter(Rows.left:is())
ns.Present = Rows:filter(Rows.pick:is()):filter(Rows.left:is_not())
ns.Absent:with_namespace(ns).presence = 1
ns.Present:with_namespace(ns).presence = 2
return true
"#;
    let report = Model::new(&[("demo/model.lua", source)]).rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    assert_eq!(metric_cells(&report, "bounds", "direct").len(), 2);
    assert_eq!(metric_cells(&report, "bounds", "combined").len(), 2);
    assert_eq!(metric_cells(&report, "bounds", "nested").len(), 2);
    assert_eq!(metric_cells(&report, "bounds", "literal").len(), 2);
    assert_eq!(metric_cells(&report, "bounds", "presence").len(), 2);
}
