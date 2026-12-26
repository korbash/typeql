//! Inspect types of public DSL expressions after a saved build.
use super::*;
use typeql_core::Engine;

#[path = "conditional_fields.rs"]
mod conditional_fields;

fn shape(dtype: &Value) -> String {
    if let Some(base) = dtype["Base"]["Builtin"].as_str() {
        return base.into();
    }
    if let Some(base) = dtype["Base"]["Declared"].as_object() {
        return format!(
            "{}.{}",
            base["namespace"].as_str().unwrap(),
            base["name"].as_str().unwrap()
        );
    }
    let node = &dtype["Set"];
    match node["tag"].as_str() {
        Some("literal") => {
            let primitive = shape(&node["primitive"]);
            match (primitive.as_str(), node["value"].as_bool()) {
                ("Bool", Some(false)) => "False".into(),
                ("Bool", Some(true)) => "True".into(),
                _ => format!("{primitive}<{}>", node["value"]),
            }
        }
        Some("empty") => "Empty".into(),
        Some("intersection") => {
            let children = node["parts"].as_array().unwrap();
            if let [left, right] = children.as_slice() {
                // Preserve exact subset equality for A & (A | B).
                for (candidate, union) in [(left, right), (right, left)] {
                    let union = &union["Set"];
                    if union["tag"] == "union"
                        && union["parts"].as_array().unwrap().contains(candidate)
                    {
                        return shape(candidate);
                    }
                }
            }
            let mut parts = children.iter().map(shape).collect::<Vec<_>>();
            parts.sort();
            format!("({})", parts.join("&"))
        }
        Some("union") => {
            let children = node["parts"].as_array().unwrap();
            let mut parts = children
                .iter()
                .filter(|child| {
                    let node = &child["Set"];
                    node["tag"] != "literal" || !children.contains(&node["primitive"])
                })
                .map(shape)
                .collect::<Vec<_>>();
            parts.sort();
            parts.join("|")
        }
        Some("refinement") => {
            let step = node["step"].as_f64();
            match (
                node["predicate"].as_str(),
                node["temporal"].as_str(),
                node["unit"].as_str(),
                step,
            ) {
                (Some("integer"), Some(""), Some(""), None) => "Integer",
                (_, Some("instant"), Some("minute"), Some(60.0)) => "Minute",
                (_, Some("instant"), Some("hour"), Some(3600.0)) => "Hour",
                (_, Some("instant"), Some("day"), Some(86400.0)) => "Day",
                (_, Some("instant"), Some("month"), None) => "Month",
                (_, Some("instant"), Some("year"), None) => "Year",
                (_, Some("duration"), Some(""), Some(60.0)) => "Minutes",
                (_, Some("duration"), Some(""), Some(3600.0)) => "Hours",
                (_, Some("duration"), Some(""), Some(86400.0)) => "Days",
                _ => panic!("unexpected refinement {dtype}"),
            }
            .into()
        }
        Some("product") => {
            let fields = node["fields"].as_array().unwrap();
            if fields.first().is_some_and(|field| field["name"] == "1") {
                let parts = fields
                    .iter()
                    .enumerate()
                    .map(|(index, field)| {
                        assert_eq!(field["name"], (index + 1).to_string());
                        shape(&field["type"])
                    })
                    .collect::<Vec<_>>();
                format!("({})", parts.join(" * "))
            } else {
                let fields = fields
                    .iter()
                    .map(|field| {
                        format!(
                            "{}={}",
                            field["name"].as_str().unwrap(),
                            shape(&field["type"])
                        )
                    })
                    .collect::<Vec<_>>();
                format!("{{{}}}", fields.join(", "))
            }
        }
        _ => panic!("unexpected saved type {dtype}"),
    }
}

fn types(source: &str, expected: &[(&str, &str)]) {
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    assert!(model.command(&["owner", "stop"]).status.success());
    let saved = Engine::open(model.0.join(".typeql/model.redb"))
        .unwrap()
        .published()
        .unwrap();
    let mut mismatches = Vec::new();
    for &(name, want) in expected {
        let cell = metric(&report, "observed", name);
        let target = typeql_core::read_model::InspectTarget::Cell { cell: cell.into() };
        let result = serde_json::to_value(saved.inspect(target).unwrap()).unwrap();
        let dtype = &result["result"]["type"]["Metric"]["result"];
        let actual = shape(dtype);
        if actual != want {
            mismatches.push(format!("{name}: got {actual}, expected {want}"));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[test]
fn saved_type_inspection_preserves_temporal_precision_and_nullable_windows() {
    types(
        r#"

local ns=tq.namespace('input')
ns.Event=tq.dimension{key=tq.Integer}
local Event=ns.Event:with_namespace(ns)
for name,dtype in pairs{
  identifier=tq.Integer, at=tq.Time, maybe=tq.Time|nil, duration=tq.Hours,
  minutes=tq.Minutes, days=tq.Days, months=tq.Months, years=tq.Years,
  date_text=tq.String, clock=tq.TimeOfDay, year=tq.Year,
} do Event:declare(name,dtype) end
local hour=Event.at:to_hour()
local out=Event:with_namespace(tq.namespace('observed'))
out.hour=hour
out.finer=hour:to_minute()
out.plus=hour+Event.duration*2
out.reverse=Event.duration*2+hour
out.minutes=hour+Event.minutes
out.days=Event.at:to_month()+Event.days
out.months=Event.at:to_month()+Event.months
out.years=Event.at:to_year()+Event.years
out.elapsed=hour-hour
out.year_month=Event.at:to_year()-Event.at:to_month()
out.add_durations=Event.duration+Event.duration
out.scale=Event.duration*2
out.divide_duration=Event.duration/2
out.negate=-Event.duration
out.add_integer=Event.identifier+1
out.divide_integer=Event.identifier/2
out.maybe=Event.maybe:to_hour()+Event.duration
out.epoch=Event.identifier:to_datetime{unit='millisecond'}
out.parsed=Event.date_text:to_datetime{format='YYYY-MM-DD'}
out.difference=Event.at:diff(Event.at,{unit='hour'})
out.timezone=Event.at:to_timezone('UTC')
out.clock_hour=Event.clock:to_hour()
out.year_number=Event.year:to_number()
out.clock=Event.at:to_time()
out.date=Event.date_text:to_date{format='YYYY-MM-DD'}
out.position=Event.maybe:row_number{order_by={Event.at,Event.identifier}}
out.previous=Event.at:lag{order_by=Event.identifier,partition_by={Event.at},offset=2}
out.maybe_previous=Event.maybe:lag{order_by=Event.identifier}
out.cast=hour:as_type(tq.Time)
out.maybe_cast=Event.maybe:to_hour():as_type(tq.Time)
out.literal=Event.at:literal('2026-01-01T01:00:00Z',tq.Hour)
out.plain=Event.at:literal('plain')
out.nullish=Event.at:literal(nil,tq.Time)
out.shift_hour=hour+tq.hours(2)
out.shift_from_left=tq.hours(2)+hour
out.shift_minute=hour+tq.minutes(1)
out.shift_day=Event.at:to_month()+tq.days(1)
out.shift_month=Event.at:to_month()+tq.months(1)
out.shift_year=Event.at:to_year()+tq.years(1)
out.duration_sum=tq.hours(1)+Event.duration
out.maybe_shift=Event.maybe:to_hour()+tq.hours(1)
local shift=tq.hours(1)
for _,name in ipairs{'First','Second'} do
  ns[name]=tq.dimension{key=tq.Integer}
  local row=ns[name]:with_namespace(ns)
  row:declare('at',tq.Hour)
  local shifted=row:with_namespace(tq.namespace('observed'))
  shifted[name..'_left']=shift+row.at
  shifted[name..'_right']=row.at+shift
end
local unit=tq.Unit:with_namespace(tq.namespace('observed'))
unit.shift=shift+tq.minutes(1)
local obs=tq.namespace('observed');tq.set_default_namespace(obs)
local keys=tq.Hour:with_namespace(obs)
keys.total=Event.duration:sum{by=hour}
keys.avg=Event.duration:avg{by=hour}
local count=Event:count{by=hour}
obs.Rows=count:defined()
local key=hour:image{'group_hour'}
local grouped=obs.Rows:with_namespace(obs)
grouped.group_hour=key.group_hour
grouped.group_count=count
grouped.group_previous=grouped.group_count:lag{order_by={hour}}
grouped.group_delta=grouped.group_count-grouped.group_previous
grouped.group_position=count:row_number{order_by={hour}}
Event:declare('category',tq.String|nil)
Event:declare('score',tq.Number|nil)
out.category=Event.category:top{by=Event.score,other='Other'}
out.category_nullable=Event.category:top{by=Event.score,limit=2}
return out
"#,
        &[
            ("hour", "Hour"),
            ("finer", "Hour"),
            ("plus", "Hour"),
            ("reverse", "Hour"),
            ("minutes", "Minute"),
            ("days", "Day"),
            ("months", "Month"),
            ("years", "Year"),
            ("elapsed", "Hours"),
            ("year_month", "Days"),
            ("add_durations", "Hours"),
            ("scale", "Hours"),
            ("divide_duration", "Duration"),
            ("negate", "Hours"),
            ("add_integer", "Integer"),
            ("divide_integer", "Number"),
            ("maybe", "Hour|Null"),
            ("epoch", "Time"),
            ("parsed", "Null|Time"),
            ("difference", "Number"),
            ("timezone", "Time"),
            ("clock_hour", "Number"),
            ("year_number", "Number"),
            ("clock", "TimeOfDay"),
            ("date", "Day|Null"),
            ("position", "Integer"),
            ("previous", "Null|Time"),
            ("maybe_previous", "Null|Time"),
            ("cast", "Time"),
            ("maybe_cast", "Null|Time"),
            ("literal", "Hour"),
            ("plain", r#"String<"plain">"#),
            ("nullish", "Null|Time"),
            ("shift", "Minutes"),
            ("shift_hour", "Hour"),
            ("shift_from_left", "Hour"),
            ("shift_minute", "Minute"),
            ("shift_day", "Day"),
            ("shift_month", "Month"),
            ("shift_year", "Year"),
            ("duration_sum", "Hours"),
            ("maybe_shift", "Hour|Null"),
            ("category", "Null|String"),
            ("category_nullable", "Null|String"),
            ("First_left", "Hour"),
            ("First_right", "Hour"),
            ("Second_left", "Hour"),
            ("Second_right", "Hour"),
            ("total", "Hours|Null"),
            ("avg", "Duration|Null"),
            ("group_hour", "Hour"),
            ("group_count", "Integer"),
            ("group_previous", "Integer|Null"),
            ("group_delta", "Integer|Null"),
            ("group_position", "Integer"),
        ],
    );
}

#[test]
fn saved_types_follow_guards_and_keep_the_exact_falsy_and_null_branches() {
    types(
        r#"

local ns=tq.namespace('input')
ns.Row=tq.dimension{key=tq.Integer}
local Row=ns.Row:with_namespace(ns)
for name,dtype in pairs{value=tq.Number|nil,other=tq.Number,flag=tq.Bool|nil,other_flag=tq.Bool|nil,
  text=tq.String|nil,null_input=(tq.Empty|nil)} do Row:declare(name,dtype) end
local out=Row:with_namespace(tq.namespace('observed'))
local positive=Row.value:gt(0)
out.narrowed=positive:choose(Row.value*2,0)
out.fallback=positive:choose(0,Row.value)
out.guard=Row.value:is_not():choose(Row.value,0)
out.negative_guard=Row.value:is():choose(0,Row.value)
out.unproven=Row.flag:choose(Row.other,Row.value)
out.original=Row.value
out.optional=Row.flag:choose(Row.value,nil)
out.maybe_false=Row.flag:choose(false,Row.flag)
out.maybe_true=Row.flag:choose(Row.flag,true)
out.independent_flag=Row.flag:choose(false,Row.other_flag)
out.maybe_text=Row.flag:choose('',Row.text)
out.coalesced=Row.value:coalesce(nil,0,nil)
out.ordered=Row.value:coalesce(0,1)
out.coalesced_flag=Row.flag:coalesce(nil,false,nil)
out.coalesced_text=Row.text:coalesce(nil,'',nil)
out.no_fallback=Row.value:coalesce(nil)
out.choose_zero=Row.null_input:choose(1,0)
out.choose_false=Row.null_input:choose(true,false)
out.choose_empty=Row.null_input:choose('missing','')
out.coalesce_zero=Row.null_input:coalesce(0)
out.coalesce_false=Row.null_input:coalesce(false)
out.coalesce_empty=Row.null_input:coalesce('')
out.nullable_zero=Row.flag:choose(0,nil)
out.nullable_false=Row.flag:choose(nil,false)
out.trailing_nil=Row.flag:choose(false,nil)
out.round_nil=Row.value:round(nil)
out.equal=Row.value:eq(Row.value)
out.different=Row.value:ne(Row.value)
out.null_only=nil
out.first_nil=tq.tuple(nil,Row.value)
out.last_nil=tq.tuple(Row.value,nil)
out.record=tq.tuple{absent=nil,zero=Row.value:coalesce(0),flag=false,text=''}
local side=Row:case{{Row.other:is(0),'buy'},default='sell'}
out.side=side
out.mapped=Row:case{{side:is('buy'),'site'},{side:is('sell'),'user'}}
out.incomplete=Row:case{{side:is('buy'),'site'},default=nil}
out.missing=Row:case{{side:is('buy'),nil},{side:is('sell'),'user'},default=nil}
out.choice=positive:choose('cv','lite')
out.finite=Row:case{{Row.other:is(0),'cv'},default='lite'}
out.nullable=Row:case{{Row.other:is(0),'cv'}}
out.completed=out.nullable:coalesce('lite')
out.open_text=Row.text:coalesce('cv')
return out
"#,
        &[
            ("narrowed", "Null|Number"),
            ("fallback", "Null|Number"),
            ("guard", "Number"),
            ("negative_guard", "Number"),
            ("unproven", "Null|Number"),
            ("original", "Null|Number"),
            ("optional", "Null|Number"),
            // true selects false, false reads the same flag (false), and
            // null selects neither arm. A different flag stays unrestricted.
            ("maybe_false", "False|Null"),
            ("maybe_true", "Null|True"),
            ("independent_flag", "Bool|Null"),
            ("maybe_text", "Null|String"),
            ("coalesced", "Number"),
            ("ordered", "Number"),
            ("coalesced_flag", "Bool"),
            ("coalesced_text", "String"),
            ("no_fallback", "Null|Number"),
            ("choose_zero", "Null"),
            ("choose_false", "Null"),
            ("choose_empty", "Null"),
            ("coalesce_zero", "Number<0>"),
            ("coalesce_false", "False"),
            ("coalesce_empty", r#"String<"">"#),
            ("nullable_zero", "Null|Number<0>"),
            ("nullable_false", "False|Null"),
            ("trailing_nil", "False|Null"),
            ("round_nil", "Null"),
            ("equal", "Bool|Null"),
            ("different", "Bool|Null"),
            ("null_only", "Null"),
            ("first_nil", "(Null * Null|Number)"),
            ("last_nil", "(Null|Number * Null)"),
            ("record", r#"{flag=False, text=String<"">, zero=Number}"#),
            ("side", r#"String<"buy">|String<"sell">"#),
            ("mapped", r#"String<"site">|String<"user">"#),
            ("incomplete", r#"Null|String<"site">"#),
            ("missing", r#"Null|String<"user">"#),
            ("choice", r#"Null|String<"cv">|String<"lite">"#),
            ("finite", r#"String<"cv">|String<"lite">"#),
            ("nullable", r#"Null|String<"cv">"#),
            ("completed", r#"String<"cv">|String<"lite">"#),
            ("open_text", "String"),
        ],
    );
}

#[test]
fn boolean_operands_narrowed_to_null_in_a_case_keep_three_valued_sql() {
    let source = r#"
local ns=tq.namespace('input')
ns.Row=tq.dimension{key=tq.Integer}
local R=ns.Row:with_namespace(ns)

R:declare('b',tq.Bool|nil)
R:declare('c',tq.Bool|nil)
local t=tq.catalog{schema=ns.Row,rows={
    {id=1,b=true}, {id=2,b=false,c=true}, {id=3,b=false,c=false},
    {id=4,c=true}, {id=5,c=false}, {id=6}
}}
t.id=R.id.key[1]
t.b=R.b
t.c=R.c
ns.ROWS=t
local out=R:with_namespace(tq.namespace('report'))
out.identifier=R.id.key[1]
local guarded=R:case{{R.b,R.c}}
-- In every default guarded is exactly null. The other operand may decide.
out.by_and=R:case{{R.b,false},default=guarded:and_(R.c)}
out.by_or=R:case{{R.b,true},default=R.c:or_(guarded)}
out.negated=R:case{{R.b,true},default=guarded:and_(true):not_()}
out.literal_and=R.c:and_(nil)
out.literal_or=R.b:literal(nil):or_(R.c)
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_errors(&report, &[]);
    let actual = ["by_and", "by_or", "negated", "literal_and", "literal_or"].map(|name| {
        let id = metric(&report, "report", name);
        let result = model.rpc("typeql/inspect", json!({"cell":id}));
        shape(&result["result"]["type"]["Metric"]["result"])
    });
    assert_eq!(
        actual,
        [
            "False|Null",
            "Null|True",
            "Null|True",
            "False|Null",
            "Null|True"
        ]
    );
    let query = model.command(&["sql", "demo/model.lua"]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    let sql = String::from_utf8(query.stdout).unwrap();
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[],"queries":[{
                "name":"boolean operands narrowed to null","sql":sql,"parameters":[],"expected":[
                    {"identifier":1,"by_and":false,"by_or":true,"negated":true,"literal_and":null,"literal_or":null},
                    {"identifier":2,"by_and":null,"by_or":true,"negated":null,"literal_and":null,"literal_or":true},
                    {"identifier":3,"by_and":false,"by_or":null,"negated":null,"literal_and":false,"literal_or":null},
                    {"identifier":4,"by_and":null,"by_or":true,"negated":null,"literal_and":null,"literal_or":true},
                    {"identifier":5,"by_and":false,"by_or":null,"negated":null,"literal_and":false,"literal_or":null},
                    {"identifier":6,"by_and":null,"by_or":null,"negated":null,"literal_and":null,"literal_or":null}
                ]
            }]}),
            false
        ),
        1
    );
}

#[test]
fn saved_product_roles_constants_and_nested_projection_types_are_exact() {
    types(
        r#"

local ns=tq.use('records')
ns.A=tq.dimension{key=tq.Integer}
ns.B=tq.dimension{key=tq.Integer}
local A,B=ns.A,ns.B
local row=A:with_namespace(ns)
row:declare('is_null',tq.String)
row:declare('value',tq.Number)
row:declare('optional',tq.Number|nil)
B:with_namespace(ns):declare('relation',A|nil)
row.payload=tq.tuple{buyer=row.value,seller=row.value+1,nested=tq.tuple{amount=row.value,flag=false}}
row.paired=tq.tuple(row.value,row.value+2)
local obs=tq.namespace('observed')
local named=tq.product{buyer=A,seller=A,details=tq.product{flag=tq.Bool,text=tq.String}}
ns:with_fields_in(tq.file_namespace("named_roles")).Named=named
local roles=ns.Named:with_namespace(obs)
roles.buyer_role=named.buyer
roles.seller_role=named.seller
roles.flag_role=named.details.flag
roles.negated=named.details.flag:not_()
ns.Same=A*A
local same=ns.Same
local pair=same:with_namespace(obs)
pair.left_role=same[1]
pair.right_role=same[2]
ns.Nested=(A*B)*A
local nested=ns.Nested
nested:with_namespace(obs).nested_role=nested[2]
ns.Tagged=A*tq.Number
local tagged=ns.Tagged
tagged:with_namespace(obs).tagged=tagged[1].is_null
ns.Builtin=tq.Number*tq.String
local builtin=ns.Builtin
builtin:with_namespace(obs).floored=builtin[1]:floor()
local static=tq.product{flag=tq.Bool,missing=(tq.Empty|nil)}
ns:with_fields_in(tq.file_namespace("static_roles")).Static=static
ns.Static:with_namespace(obs).static_flag=static.flag
ns.Static:with_namespace(obs).static_missing=static.missing
local equal=tq.product{left=tq.String,right=tq.String,stamp=tq.Hour}
ns:with_fields_in(tq.file_namespace("equal_roles")).Equal=equal
ns.Equal:with_namespace(obs).text_left=equal.left
ns.Equal:with_namespace(obs).text_right=equal.right
ns.Equal:with_namespace(obs).stamp=equal.stamp
local outro=row:with_namespace(obs)
outro.buyer=row.payload.buyer
outro.seller=row.payload.seller
outro.nested_amount=row.payload.nested.amount
outro.paired_left=row.paired[1]
B:with_namespace(obs).paired_right=B:with_namespace(ns).relation.paired[2]
local v=tq.tuple{amount=0,currency='usd',flag=false,note=''}
local unit=tq.Unit:with_namespace(obs)
unit.tuple=v
unit.amount=v.amount
unit.currency=v.currency
unit.flag=v.flag
unit.note=v.note
unit.pair=tq.tuple(0,false)
unit.triple=tq.tuple(0,false,'')
unit.nested_pair=tq.tuple(tq.tuple(0,false),'')
local borrowed=tq.tuple
unit.borrowed=borrowed(0,false)
unit.singleton=tq.unit
local fixed=tq.tuple{amount=0,currency='usd'}
local first=tq.tuple{amount=row.optional,currency='usd'}
local second=tq.tuple{a='usd',z=row.optional}
outro.plus=fixed.amount+row.optional
outro.selected=v.flag:choose(0,row.optional)
outro.first=first.currency
outro.second=second.a
outro.zero=0
outro.false_value=false
outro.empty_text=''
outro.event=row.value*2
outro.same_event=row.value*2
local last
for i=1,80 do last=tq.tuple(row.value,i) end
outro.last=last
outro.calculation=-(row.value*2+1)
return outro
"#,
        &[
            ("buyer_role", "records.A"),
            ("seller_role", "records.A"),
            ("flag_role", "Bool"),
            ("negated", "Bool"),
            ("left_role", "records.A"),
            ("right_role", "records.A"),
            ("nested_role", "records.B"),
            ("tagged", "String"),
            ("floored", "Integer"),
            ("static_flag", "Bool"),
            ("static_missing", "Null"),
            ("text_left", "String"),
            ("text_right", "String"),
            ("stamp", "Hour"),
            ("buyer", "Number"),
            ("seller", "Number"),
            ("nested_amount", "Number"),
            ("paired_left", "Number"),
            ("paired_right", "Null|Number"),
            (
                "tuple",
                r#"{amount=Number<0>, currency=String<"usd">, flag=False, note=String<"">}"#,
            ),
            ("amount", "Number<0>"),
            ("currency", r#"String<"usd">"#),
            ("flag", "False"),
            ("note", r#"String<"">"#),
            ("pair", "(Number<0> * False)"),
            ("triple", r#"(Number<0> * False * String<"">)"#),
            ("nested_pair", r#"((Number<0> * False) * String<"">)"#),
            ("borrowed", "(Number<0> * False)"),
            ("singleton", "Unit"),
            ("plus", "Null|Number"),
            ("selected", "Null|Number"),
            ("first", r#"String<"usd">"#),
            ("second", r#"String<"usd">"#),
            ("zero", "Number"),
            ("false_value", "Bool"),
            ("empty_text", "String"),
            ("event", "Number"),
            ("same_event", "Number"),
            ("last", "(Number * Number<80>)"),
            ("calculation", "Number"),
        ],
    );
}

#[test]
fn saved_scope_selection_keeps_qualified_partial_and_renamed_results() {
    types(
        r#"

local base=tq.use('original')
local alternate=tq.use('specific')
local alias=tq.use('alias')
local renamed=tq.use('computed',{rename={extra='double_price',price='string_price'}})
base.User=tq.dimension{key=tq.Number}
base.Bot=tq.dimension(base.User)
base.Other=tq.dimension{key=tq.Number}
base.Outsider=tq.dimension{key=tq.Number}
local User,Bot=base.User,base.Bot
local user,bot=User:with_namespace(base),Bot:with_namespace(base)
local out=tq.namespace('observed')

user:declare('price',tq.Number)
user:declare('email',tq.String|nil)
user:declare('phone',tq.String|nil)
user:declare('reference',User|nil)
user.value=7
Bot:with_namespace(alternate).value='bot'
bot.missing=nil
User:with_namespace(alias).value=user.value
local computed=User:with_namespace(renamed)
computed.price=user.price:to_string()
computed.extra=user.price*2
local imported=User:with_namespace(renamed:only{'price','extra'}:rename{extra='double_price'})
out.Mixed=tq.one_of{User,base.Other}
local mixed=out.Mixed
local mixed_view=mixed:with_namespace(renamed:rename{extra='double_price'})
out.Filtered=User:filter(user.id.key[1]:eq(1))
local filtered=out.Filtered:with_namespace(renamed)
local user_out=User:with_namespace(out)
user_out.base=user.price
user_out.value=user.value
user_out.same=User:with_namespace(alias).value
user_out.double_price=imported.double_price
user_out.computed=computed.price
user_out.email=user.email
user_out.phone=user.phone
user_out.reference=user.reference
user_out.reference_id=user.reference.id.key[1]
user_out.identity_fact=user.id.key[1]:inverse(user.id.key[1])
user_out.same_fact=user_out.identity_fact
user_out.identity=user.id.key[1]
Bot:with_namespace(out).specific=Bot:with_namespace(alternate).value
Bot:with_namespace(out).missing=Bot.missing
mixed:with_namespace(out).partial_price=mixed_view.price
mixed:with_namespace(out).partial_double=mixed_view.double_price
filtered:with_namespace(out).filtered_price=filtered.price
out.Flags=tq.one_of{User,base.Other}
local flags=out.Flags
flags:with_namespace(renamed).is_bot=flags:is(Bot)
user_out.renamed_flag=User:with_namespace(renamed:only{'is_bot'}).is_bot
out.Family=User|base.Other
local family=out.Family:with_namespace(alternate)
family.family=7
user_out.family=User:with_namespace(alternate).family
user_out.family_scaled=User:with_namespace(alternate).family*2
base.Other:with_namespace(out).family_other=base.Other:with_namespace(alternate).family
mixed:with_namespace(out).family_all=family.family
out.All=User|base.Other|base.Outsider
local all=out.All
all:with_namespace(out).family_partial=all:with_namespace(alternate).family
return user_out
"#,
        &[
            ("base", "Number"),
            ("value", "Number"),
            ("same", "Number"),
            ("double_price", "Number"),
            ("computed", "String"),
            ("email", "Null|String"),
            ("phone", "Null|String"),
            ("reference", "Null|original.User"),
            ("reference_id", "Null|Number"),
            ("identity_fact", "Null|original.User"),
            ("same_fact", "Null|original.User"),
            ("identity", "Number"),
            ("specific", "String"),
            ("missing", "Null"),
            ("partial_price", "Null|String"),
            ("partial_double", "Null|Number"),
            ("filtered_price", "String"),
            ("renamed_flag", "Bool"),
            ("family", "Number"),
            ("family_scaled", "Number"),
            ("family_other", "Number"),
            ("family_all", "Number"),
            ("family_partial", "Null|Number"),
        ],
    );
}

#[test]
fn saved_membership_types_are_total_and_nominal_branches_keep_their_carriers() {
    types(
        r#"

local ns=tq.use('participants')
ns.Person=tq.dimension{key=tq.Integer}
ns.Machine=tq.dimension{key=tq.Integer}
ns.Row=tq.dimension{key=tq.Integer}
ns.View=tq.dimension{key=tq.Integer}
local Person,Machine=ns.Person,ns.Machine
local Row,View=ns.Row:with_namespace(ns),ns.View:with_namespace(ns)
Person:with_namespace(ns):declare('bonus',tq.Number|nil)
Row:declare('actor',Person|Machine)
Row:declare('value',tq.Number|nil)
Row:declare('flag',tq.Bool|nil)
Row:declare('person',Person)
View:declare('record',Row)
View:declare('flag',tq.Bool|nil)
local obs=tq.namespace('observed')
local result=Row:with_namespace(obs)
result.person_case=Row:case{{Row.actor:is(Person),Row.actor},default=nil}
result.machine_case=Row:case{{Row.actor:is(Machine),Row.actor},default=nil}
result.actor=Row.actor
result.link=Row.flag:choose(Row.person:as_type(Person),nil)
result.link_bonus=result.link.bonus
local projected=View:with_namespace(obs)
projected.nested=View.flag:choose(View.record.person:as_type(Person),nil)
projected.nested_bonus=projected.nested.bonus
local values={
  Row.value:is(),Row.value:is(tq.Number|nil),Row.value:is(tq.Number),Row.value:is_not(tq.Number),
  Row:is(Row.flag),Row.value:is(0,tq.Number,nil),Row.value:is({}),Row.value:is_not({}),Row.value:is(nil,{0,1})
}
local targets={};for i=1,300 do targets[i]=i end
values[10]=Row.value:is(targets)
for i,check in ipairs(values) do result['check_'..i]=check end
local code=Row:case{{Row.value:is(0),'open'},default='closed'}
result.code=code
result.narrowed=Row:case{{code:is('open'),code},default=nil}
local condition=Row.value:gt(0)
result.borrowed=condition:choose('positive','other')
result.built=Row.value:literal('builder')
return result
"#,
        &[
            ("person_case", "Null|participants.Person"),
            ("machine_case", "Null|participants.Machine"),
            ("actor", "participants.Machine|participants.Person"),
            ("link", "Null|participants.Person"),
            ("link_bonus", "Null|Number"),
            ("nested", "Null|participants.Person"),
            ("nested_bonus", "Null|Number"),
            ("check_1", "Bool"),
            ("check_2", "True"),
            ("check_3", "Bool"),
            ("check_4", "Bool"),
            ("check_5", "Bool"),
            ("check_6", "Bool"),
            ("check_7", "False"),
            ("check_8", "True"),
            ("check_9", "Bool"),
            ("check_10", "Bool"),
            ("code", r#"String<"closed">|String<"open">"#),
            ("narrowed", r#"Null|String<"open">"#),
            ("borrowed", r#"Null|String<"other">|String<"positive">"#),
            ("built", r#"String<"builder">"#),
        ],
    );
}

#[test]
fn saved_identity_lookups_aggregate_results_and_inverse_references_keep_exact_returns() {
    types(
        r#"

tq.set_default_namespace(tq.file_namespace('group_keys'))
local ns=tq.use('input')
ns.Calendar=tq.dimension{key=tq.Day}
ns.Event=tq.dimension{key=tq.Integer}
ns.User=tq.dimension{key=tq.String}
ns.Purchase=tq.dimension{key=tq.Integer}
local calendar=ns.Calendar:with_namespace(ns)
local event=ns.Event:with_namespace(ns)
local user=ns.User:with_namespace(ns)
local purchase=ns.Purchase:with_namespace(ns)
calendar:declare('day',tq.Day,{inverse=true})
event:declare('key',tq.product{source=tq.String,code=tq.String},{inverse=true})
event:declare('day',tq.Day)
event:declare('amount',tq.Number)
user:declare('email',tq.String,{inverse=true})
purchase:declare('buyer_email',tq.String|nil)
purchase:declare('user',ns.User|nil)
local obs=tq.namespace('observed')
local out=calendar:with_namespace(obs)
local key=tq.tuple{day=event.day,code=event.key.code}
local grouped=event.amount:sum{by=key}
out.day=calendar.day
out.total=event.amount:sum{by=event.day}:at(calendar.day)
local event_out=event:with_namespace(obs)
event_out.source=event.key.source
event_out.code=event.key.code
event_out.previous=event.day-tq.days(1)
event_out.next_day=tq.days(1)+event.day
event_out.next_month=event.day+tq.months(1)
event_out.shifted=event.day+tq.hours(1)
event_out.lookup=grouped:at(tq.tuple{day=event_out.previous,code=event.key.code})
local summary=tq.Unit:with_namespace(obs)
summary.count_tuple=tq.tuple{count=event:count(),label='summary'}
summary.count_result=summary.count_tuple.count
local buyers=purchase:with_namespace(obs)
buyers.relation=purchase.user
buyers.buyer=user.email:inverse(purchase.buyer_email)
buyers.none=user.email:inverse(nil)
return out
"#,
        &[
            ("day", "Day"),
            ("total", "Null|Number"),
            ("source", "String"),
            ("code", "String"),
            ("previous", "Day"),
            ("next_day", "Day"),
            ("next_month", "Day"),
            ("shifted", "Hour"),
            ("lookup", "Null|Number"),
            ("count_result", "Integer|Null"),
            ("relation", "Null|input.User"),
            ("buyer", "Null|input.User"),
            ("none", "Null"),
        ],
    );
}

/// Review 7: union normalization (4.7), strict top (4.2), division (4.5),
/// case exhaustiveness with a dynamic member (4.8), cube axes (4.9) and
/// exact constant and domain proofs (5.9, 5.11).
#[test]
fn saved_types_normalize_unions_and_follow_strict_operations() {
    types(
        r#"

local ns=tq.namespace('input')
ns.User=tq.dimension{key=tq.Integer}
ns.Bot=tq.dimension{key=tq.Integer}
ns.Row=tq.dimension{key=tq.Integer}
ns.VIP=tq.dimension(ns.User)
local User=ns.User:with_namespace(ns)
local Row=ns.Row:with_namespace(ns)
User:declare('age',tq.Number|nil)
User:declare('email',tq.String|nil)
ns.Bot:with_namespace(ns):declare('kind',tq.String)
Row:declare('qty',tq.Integer)
Row:declare('note',tq.String|nil)
Row:declare('day',tq.Day|nil)
Row:declare('score',tq.Number)
Row:declare('w',tq.Day|tq.Time)
Row:declare('x',tq.Integer|tq.Number|nil)
Row:declare('y',ns.VIP|ns.User)
Row:declare('z',tq.Empty|ns.User)
tq.use(ns)
local obs=tq.namespace('observed')
tq.use(obs)
local out=Row:with_namespace(obs)
out.w=Row.w
out.x=Row.x
out.y=Row.y
out.z=Row.z
out.top=Row.note:top{by=Row.score,limit=1,other='other'}
out.ratio=Row.qty/Row.score
out.half=Row.qty/2
out.by_zero=Row.qty/0
out.abs=Row.qty:abs()
local unit=tq.Unit:with_namespace(obs)
unit.three=tq.value(tq.Integer,1)+2
unit.none=tq.Empty:count()
local Adults=User:filter(User.age:gt(18))
ns.Act=tq.one_of{Adults,ns.Bot}
local Act=ns.Act
local act=Act:with_namespace(obs)
act.side=Act:case{{Act:is(Adults),1},{Act:is(ns.Bot),2}}
act.open=Act:case{{Act:is(ns.Bot),2}}
ns.Only=tq.one_of{ns.User}
ns.Only:with_namespace(obs).single=1
ns.Emailed=User.email:defined()
local Emailed=ns.Emailed
ns.Both=Emailed & ns.User
ns.Both:with_namespace(obs).mark=1
local emailed=Emailed:with_namespace(obs)
emailed.seen=emailed.mark
local report=tq.use('probe_cube').build
local cube=report(Row,nil,function(input) return {note=input.note,day=input.day} end,
  {'note','day'},{{'note','day'},{'note'},{}},
  {n=function(input,key) return input:count{by=key} end})
local tagged=Row:case{{Row.qty:is(1),tq.tuple(Row.qty,'k')},default=tq.tuple(Row.qty,'l')}
local Tagged=tagged:image{'q','src'}
tq.set_default_namespace(obs)
ns.Cube=cube
ns.Tagged=Tagged
return out
"#,
        &[
            ("w", "Time"),
            ("x", "Null|Number"),
            ("y", "input.User"),
            ("z", "input.User"),
            ("top", "Null|String"),
            ("ratio", "Null|Number"),
            ("half", "Number"),
            ("by_zero", "Null|Number"),
            ("abs", "Integer"),
            ("three", "Integer"),
            ("none", "Null"),
            ("side", "Number<1>|Number<2>"),
            ("open", "Null|Number<2>"),
            ("single", "Number"),
            ("seen", "Number"),
            ("note", "String|Unit"),
            ("day", "Day|Unit"),
            ("q", "Integer"),
            ("src", r#"String<"k">|String<"l">"#),
        ],
    );
}
