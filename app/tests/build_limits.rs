//! Review 8, step 4: limits of model execution on the build path (semantics
//! §3.3). Every scenario is checked on a warm owner and on a fresh copy.
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Model {
    root: PathBuf,
    environment: Vec<(&'static str, String)>,
}
impl Model {
    fn new(files: &[(&str, &str)], environment: &[(&'static str, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!("typeql-limits-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":sdk}).to_string(),
        )
        .unwrap();
        let model = Self {
            root,
            environment: environment
                .iter()
                .map(|(name, value)| (*name, value.to_string()))
                .collect(),
        };
        for (path, source) in files {
            model.write(path, source.as_bytes());
        }
        model
    }
    fn write(&self, path: &str, source: &[u8]) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    fn command(&self, root: &Path, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"));
        command
            .args(args)
            .current_dir(root)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE")
            .env_remove("TYPEQL_SNOWFLAKE_OWNER")
            .env_remove("TYPEQL_SNOWFLAKE_SLOT");
        for (name, value) in &self.environment {
            command.env(name, value);
        }
        command.output().unwrap()
    }
    fn rebuild_at(&self, root: &Path) -> Value {
        let output = self.command(root, &["rebuild"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
    /// Diagnostics of the warm owner, checked against a cold build of a copy.
    fn sites(&self) -> Vec<String> {
        let warm = sites(&self.root, &self.rebuild_at(&self.root));
        let cold = Model::new(&[], &[]);
        copy(&self.root, &cold.root);
        assert_eq!(
            sites(&cold.root, &self.rebuild_at(&cold.root)),
            warm,
            "warm and cold builds differ"
        );
        let _ = self.command(&cold.root, &["owner", "stop"]);
        warm
    }
}
impl Drop for Model {
    fn drop(&mut self) {
        let _ = self.command(&self.root, &["owner", "stop"]);
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.root);
        } else {
            eprintln!("retained {}", self.root.display());
        }
    }
}
fn copy(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).unwrap().flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(".typeql") {
            continue;
        }
        let target = to.join(&name);
        if entry.file_type().unwrap().is_dir() {
            fs::create_dir_all(&target).unwrap();
            copy(&entry.path(), &target);
        } else if name != "typeql.json" {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}
/// Every diagnostic as `file:line: message` with paths relative to the model.
fn sites(root: &Path, report: &Value) -> Vec<String> {
    let root = root.display().to_string();
    let mut sites = report["errors"]
        .as_array()
        .unwrap_or_else(|| panic!("diagnostic array: {report}"))
        .iter()
        .map(|error| {
            let path = error["path"].as_str().unwrap();
            let path = path.strip_prefix(&root).unwrap_or(path);
            format!(
                "{}:{}: {}",
                path.trim_start_matches('/'),
                error["line"],
                error["message"].as_str().unwrap().replace(&root, "ROOT")
            )
        })
        .collect::<Vec<_>>();
    sites.sort();
    sites
}

const ITEM: &str =
    "\nlocal ns=tq.namespace('probe')\nns.Item=tq.dimension{key=tq.Integer}\n";

fn single(source: &str, environment: &[(&'static str, &str)]) -> Vec<String> {
    Model::new(
        &[(
            "demo/model.lua",
            &format!("{ITEM}{source}\nreturn ns.Item\n"),
        )],
        environment,
    )
    .sites()
}

/// 4.6: random numbers, heap statistics and addresses are not inputs.
#[test]
fn model_results_do_not_depend_on_random_numbers_heap_statistics_or_addresses() {
    let unavailable = |name: &str| {
        format!("demo/model.lua:4: {name} is unavailable to model code: a module result depends only on saved sources")
    };
    assert_eq!(
        single("error('R '..math.random(1,1000000000))", &[]),
        [unavailable("math.random")]
    );
    assert_eq!(
        single("math.randomseed(7)", &[]),
        [unavailable("math.randomseed")]
    );
    assert_eq!(
        single("error('R '..collectgarbage('count'))", &[]),
        [unavailable("collectgarbage('count')")]
    );
    assert_eq!(
        single("error(string.format('%p',{}))", &[]),
        [unavailable("string.format('%p')")]
    );
    assert_eq!(
        single("error(('%5p'):format(print))", &[]),
        [unavailable("string.format('%p')")]
    );
    // Objects without __tostring are numbered in the order they are shown.
    assert_eq!(
        single(
            "local a,b={},function() end\nerror(tostring(a)..' '..tostring(b)..' '..tostring(a)..' '..tostring(print)..' '..tostring(nil)..' '..tostring(ns.Item))",
            &[]
        ),
        ["demo/model.lua:5: table: #1 function: #2 table: #1 function: #3 nil Item"]
    );
}

/// 4.4: `ipairs(Dimension)` cannot run forever on symbolic reads.
#[test]
fn indexing_a_typeql_object_by_a_number_stops_the_module_where_it_happens() {
    let message = "TypeQL objects cannot be indexed by a number; read a metric as x.name";
    assert_eq!(
        single("for _ in ipairs(ns.Item) do end", &[]),
        [format!("demo/model.lua:4: {message}")]
    );
    let scalar = single(
        "local Item=ns.Item:with_namespace(ns)\nItem:declare('amount',tq.Number)\nlocal x=Item.amount[2]",
        &[],
    );
    assert_eq!(scalar.len(), 1, "{scalar:?}");
    assert!(scalar[0].starts_with("demo/model.lua:6: "), "{scalar:?}");
}

/// 4.4: coroutine resumes spend the module instruction budget.
#[test]
fn a_coroutine_loop_exhausts_the_instruction_budget_where_it_stops() {
    assert_eq!(
        single(
            "local co=coroutine.wrap(function() while true do coroutine.yield() end end) for i=1,1e6 do co() end",
            &[("TYPEQL_LUA_INSTRUCTION_BUDGET", "16384")]
        ),
        ["demo/model.lua:4: Lua execution budget of 16384 instructions exhausted"]
    );
}

/// 4.3: the Lua heap is limited on the build path, with a located diagnostic.
#[test]
fn growing_the_lua_heap_beyond_the_limit_fails_the_module_where_it_grows() {
    let limit = 64 * 1024 * 1024;
    assert_eq!(
        single(
            "local t={} for i=1,1e9 do t[i]=string.rep('x',1000)..i end",
            &[("TYPEQL_LSP_MEMORY_LIMIT_BYTES", &limit.to_string())]
        ),
        [format!(
            "demo/model.lua:4: Lua memory limit of {limit} bytes exceeded"
        )]
    );
    // A protected call cannot swallow it, and the next build is clean.
    let model = Model::new(
        &[(
            "demo/model.lua",
            &format!("{ITEM}pcall(function() local t={{}} for i=1,1e9 do t[i]=string.rep('x',1000)..i end end)\nreturn ns.Item\n"),
        )],
        &[("TYPEQL_LSP_MEMORY_LIMIT_BYTES", &limit.to_string())],
    );
    assert_eq!(
        model.sites(),
        [format!(
            "demo/model.lua:4: Lua memory limit of {limit} bytes exceeded"
        )]
    );
    model.write(
        "demo/model.lua",
        format!("{ITEM}return ns.Item\n").as_bytes(),
    );
    assert_eq!(model.sites(), Vec::<String>::new());
}

/// 4.2: a client that gives up stops the owner's work, and `owner stop`
/// ends a busy owner instead of timing out on it.
#[test]
fn a_busy_owner_stops_when_asked() {
    let model = Model::new(
        &[(
            "demo/model.lua",
            &format!("{ITEM}local co=coroutine.wrap(function() while true do coroutine.yield() end end) for i=1,1e12 do co() end\nreturn ns.Item\n"),
        )],
        &[("TYPEQL_LUA_INSTRUCTION_BUDGET", "1099511627776")],
    );
    let mut command = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"));
    command
        .arg("rebuild")
        .current_dir(&model.root)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env("TYPEQL_EDITOR_BRIDGE", "0")
        .env("TYPEQL_LUA_INSTRUCTION_BUDGET", "1099511627776")
        .env_remove("TYPEQL_ROOT")
        .env_remove("TYPEQL_STORE_FILE")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut client = command.spawn().unwrap();
    let metadata = model.root.join(".typeql/workspace-owner.json");
    let started = std::time::Instant::now();
    while !metadata.exists() {
        assert!(started.elapsed() < std::time::Duration::from_secs(60));
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let owner: Value = loop {
        if let Ok(value) = serde_json::from_slice(&fs::read(&metadata).unwrap()) {
            break value;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let pid = owner["pid"].as_u64().unwrap();
    std::thread::sleep(std::time::Duration::from_secs(3));
    client.kill().unwrap();
    client.wait().unwrap();
    let stop = model.command(&model.root, &["owner", "stop"]);
    assert_eq!(
        (
            stop.status.success(),
            String::from_utf8_lossy(&stop.stderr).into_owned()
        ),
        (true, String::new())
    );
    // The owner process is gone, not merely detached from its socket.
    let stopped = std::time::Instant::now();
    while Path::new(&format!("/proc/{pid}")).exists()
        && stopped.elapsed() < std::time::Duration::from_secs(5)
    {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        !Path::new(&format!("/proc/{pid}")).exists(),
        "owner {pid} still runs"
    );
    let again = model.command(&model.root, &["owner", "stop"]);
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
}

/// 4.5: a chain beyond the depth limit stops the module where it is built,
/// at the line of the loop, before Rust stores a cell for every link.
#[test]
fn a_chain_beyond_the_depth_limit_stops_at_its_loop_without_storing_every_link() {
    let depth = "formula nesting depth exceeds 1024";
    for (body, line) in [
        (
            "tq.use(ns)\nns.Item:with_namespace(ns):declare('amount',tq.Number)\nlocal x=ns.Item.amount\nfor i=1,20000 do x=x+1 end\nns.Item:with_namespace(ns).deep=x",
            7,
        ),
        ("local x=tq.dimension{key=tq.Integer}\nfor i=1,3000 do x=x|tq.dimension{key=tq.Integer} end\nns.U=x", 5),
        (
            "tq.use(ns)\nns.Item:with_namespace(ns):declare('amount',tq.Number)\nlocal a=ns.Item.amount\nlocal x=a\nfor i=1,3000 do x=tq.tuple(x,a) end\nns.Item:with_namespace(ns).deep=x",
            8,
        ),
    ] {
        let model = Model::new(
            &[(
                "demo/model.lua",
                &format!("{ITEM}{body}\nreturn ns.Item\n"),
            )],
            &[],
        );
        let report = model.rebuild_at(&model.root);
        let cells = report["attempt"]["new_cells"].as_u64().unwrap();
        assert!(cells <= 2100, "{cells} new cells for a stopped chain: {report}");
        assert_eq!(model.sites(), [format!("demo/model.lua:{line}: {depth}")]);
    }
}

/// 4.6: Lua seeds its string hash per process, so `pairs` order over string
/// keys differs between processes. Model code iterates keys in a fixed order.
#[test]
fn pairs_and_next_iterate_model_tables_in_one_order_in_every_process() {
    let keys = (1..=40)
        .map(|i| format!("k{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let mut sorted = (1..=40).map(|i| format!("k{i}")).collect::<Vec<_>>();
    sorted.sort();
    assert_eq!(
        single(
            &format!("local t={{}} for k in ('{keys}'):gmatch('[^,]+') do t[k]=true end t[3]=1 t[1.5]=1 t[true]=1 t[false]=1\nlocal s={{}} for k in pairs(t) do s[#s+1]=tostring(k) end\nlocal n,k={{}},next(t) while k~=nil do n[#n+1]=tostring(k) k=next(t,k) end\nassert(table.concat(s,',')==table.concat(n,','))\nerror(table.concat(s,','))"),
            &[]
        ),
        [format!(
            "demo/model.lua:8: 1.5,3,{},false,true",
            sorted.join(",")
        )]
    );
    // Declarations made in a pairs loop publish the same model in two
    // processes: two cold builds of the same files give equal reports.
    let fields = (1..=30)
        .map(|i| format!("f{i}=tq.Number"))
        .collect::<Vec<_>>()
        .join(",");
    let source = format!("{ITEM}tq.use(ns)\nlocal d=ns.Item:with_namespace(ns)\nfor name,dtype in pairs{{{fields}}} do d:declare(name,dtype) end\nfor name in pairs{{{fields}}} do d['twice_'..name]=d[name]*2 end\nreturn ns.Item\n");
    let report = |model: &Model| {
        let report = model.rebuild_at(&model.root);
        let text =
            json!({"cells":report["cells"],"names":report["names"],"errors":report["errors"]})
                .to_string()
                .replace(&model.root.display().to_string(), "ROOT");
        text
    };
    let first = Model::new(&[("demo/model.lua", &source)], &[]);
    let second = Model::new(&[("demo/model.lua", &source)], &[]);
    let (one, two) = (report(&first), report(&second));
    assert!(one.contains("twice_f30"), "{one}");
    assert_eq!(one, two);
}

#[test]
fn object_iteration_and_labels_survive_heap_churn_and_rebuilds() {
    let source = r#"
local map = {}
for i=1,8 do
    local discarded = {}
    local key = {}
    map[key] = string.char(96+i)
    if i%2 == 0 then collectgarbage() end
end
local s,n="",""
for _,v in pairs(map) do s=s..v end
for _,v in next,map do n=n..v end
local t=setmetatable({},{__name="Device"})
local out=tq.Unit:with_namespace(tq.namespace("out"))
out.first=s
out.second=n
out.label=tostring(t)
out.format=("%s"):format(t)
return out
"#;
    let sql = |m: &Model| {
        let run = m.command(&m.root, &["sql", "report.lua"]);
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        String::from_utf8(run.stdout).unwrap()
    };
    let m = Model::new(&[("report.lua", source)], &[]);
    let cold = sql(&m);
    assert_eq!(cold.matches("'abcdefgh'").count(), 2, "{cold}");
    assert_eq!(cold.matches("'Device: #1'").count(), 2, "{cold}");
    for i in 1..=3 {
        m.write("report.lua", format!("-- rebuild {i}\n{source}").as_bytes());
        assert_eq!(sql(&m), cold);
        let fresh = Model::new(&[("report.lua", source)], &[]);
        assert_eq!(sql(&fresh), cold);
    }
}

/// Report the cost of the request barrier separately from correctness
/// assertions. Rotate tree order on the same warm project and CLI binary.
#[test]
#[ignore = "local inventory measurement"]
fn measure_saved_tree_requests() {
    let model = Model::new(&[("report.lua", "return tq.Unit")], &[]);
    for i in 0..200 {
        fs::create_dir_all(model.root.join(format!("node_modules/dirs/{i}"))).unwrap();
        for j in 0..20 {
            model.write(&format!("node_modules/files/{i}/{j}.txt"), b"x");
        }
    }
    let run = || {
        let start = std::time::Instant::now();
        let reply = model.command(&model.root, &["sql", "report.lua"]);
        let elapsed = start.elapsed().as_micros();
        assert!(reply.status.success(), "{}", String::from_utf8_lossy(&reply.stderr));
        elapsed
    };
    let mut samples = [Vec::new(), Vec::new(), Vec::new()];
    let names = ["baseline", "dirs", "files"];
    for round in 0..6 {
        for step in 0..3 {
            let index = (round + if round < 3 { step } else { 2 - step }) % 3;
            let stored = model.root.join("node_modules").join(names[index]);
            let current = model.root.join("extra");
            if index != 0 {
                fs::rename(&stored, &current).unwrap();
            }
            run();
            samples[index].extend((0..4).map(|_| run()));
            if index != 0 {
                fs::rename(&current, &stored).unwrap();
            }
        }
    }
    for (name, mut times) in names.into_iter().zip(samples) {
        times.sort_unstable();
        eprintln!("{name} median {} us over {} requests", (times[11] + times[12]) / 2, times.len());
    }
}

#[test]
fn caught_diagnostics_use_stable_model_labels() {
    let source = r#"
local key={}
local ok,why=pcall(function() return _G[key] end)
assert(not ok)
local label=why:match("undeclared global .*$")
local ok2,option=pcall(collectgarbage,key)
assert(not ok2 and option:find(tostring(key),1,true))
local out=tq.Unit:with_namespace(tq.namespace("out"))
out.msg=label
return out
"#;
    let sql = |m: &Model| {
        let run = m.command(&m.root, &["sql", "report.lua"]);
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        String::from_utf8(run.stdout).unwrap()
    };
    let m = Model::new(&[("report.lua", source)], &[]);
    let cold = sql(&m);
    assert!(cold.contains("undeclared global table: #1"), "{cold}");
    for i in 1..=3 {
        m.write("report.lua", format!("-- rebuild {i}\n{source}").as_bytes());
        assert_eq!(sql(&m), cold);
        assert_eq!(sql(&Model::new(&[("report.lua", source)], &[])), cold);
    }
}

#[test]
fn managed_names_in_values_and_aliases_do_not_require_a_slot() {
    let source = r#"
local out=tq.Unit:with_namespace(tq.namespace("out"))
out.label=[[x"__typeql_input"y]]
out.__typeql_input=15
return out
"#;
    let m = Model::new(&[("report.lua", source)], &[]);
    for args in [
        vec!["sql", "report.lua"],
        vec!["sql", "report.lua", "--explain-cost"],
    ] {
        let run = m.command(&m.root, &args);
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let sql = String::from_utf8(run.stdout).unwrap();
        assert!(sql.contains(r#"x"__typeql_input"y"#), "{sql}");
        assert!(sql.contains(r#"AS "__typeql_input""#), "{sql}");
    }
}

#[test]
fn mixed_object_keys_deletion_and_formatting_preserve_lua_behavior() {
    let source = r#"
local a,b,c={},function() end,coroutine.create(function() end)
local map={[b]="b",[a]="a",[c]="c",[math.abs]="m",[type]="t"}
local s=""
for k,v in next,map do s=s..v;map[k]=nil end
assert(s=="tmabc",s)
local named=setmetatable({},{__name="Named",__metatable=false})
local custom=setmetatable({},{__name="Ignored",__tostring=function() return "ok" end})
assert(string.format("%%p %d %s %s %.5s",42,named,custom,a)=="%p 42 Named: #1 ok table")
assert(tostring(named)=="Named: #1" and ("%s"):format(a)=="table: #2")
assert(tostring(setmetatable({},{__name=10}))=="table: #3")
"#;
    assert_eq!(single(source, &[]), Vec::<String>::new());
}

#[test]
fn captured_tables_do_not_inherit_the_provider_hash_order() {
    let provider = r#"
local keys={a={},b={},c={},d={},e={},f={},g={},h={}}
tq.namespace('helpers').sequence=function()
    local label={}
    assert(("%s"):format(label)=="table: #1" and tostring(label)=="table: #1")
    local map,s={},""
    for k,v in pairs(keys) do map[v]=k end
    for _,v in pairs(map) do s=s..v end
    return s
end
"#;
    let consumer = r#"
local helpers=tq.use('helpers')
assert(tostring({})=="table: #1")
assert(helpers.sequence()=="abcdefgh")
assert(helpers.sequence()=="abcdefgh")
assert(tostring({})=="table: #2")
"#;
    let model = Model::new(&[("helpers.lua", provider), ("report.lua", consumer)], &[]);
    assert_eq!(model.sites(), Vec::<String>::new());
}

/// 4.5: `tq.tuple(x, x)` doubles its type each step. A type beyond the size
/// limit becomes a diagnostic instead of exponential work and storage.
#[test]
fn a_type_that_doubles_each_step_stops_at_the_size_limit() {
    let report_sites = single(
        "tq.use(ns)\nns.Item:with_namespace(ns):declare('amount',tq.Number)\nlocal x=ns.Item.amount\nfor i=1,200 do x=tq.tuple(x,x) end\nns.Item:with_namespace(ns).deep=x",
        &[],
    );
    assert_eq!(
        report_sites,
        ["demo/model.lua:7: the result type has more than 65536 nodes"]
    );
}

/// A union of `parts` literal-discriminated products whose payload types
/// alternate between Integer and String, read by `body`. A branch value
/// type-checks only when its case narrows `id` to parts of one payload type.
fn literal_parts(parts: usize, body: &str) -> String {
    format!(
        "{ITEM}tq.use(ns)\nlocal K={parts}\nlocal keys\n\
         for i=1,K do local key=tq.product{{origin=tq.value(tq.String,'k'..i),native=(i%2==1) and tq.Integer or tq.String}} keys=keys and (keys|key) or key end\n\
         local Item=ns.Item:with_namespace(ns)\nItem:declare('identifier',keys)\n\
         local function val(i) if i%2==1 then return Item.identifier.native+i else return Item.identifier.native..('s'..i) end end\n\
         local function cond(i) return Item.identifier.origin:eq('k'..i) end\n\
         {body}\nreturn ns.Item\n"
    )
}

/// Gate 6a: narrowing over heterogeneous payloads survives changes in
/// branch order, literals per branch, nesting and a filter excluding a part.
#[test]
fn case_over_heterogeneous_literal_parts() {
    let forms = [
        // Branches in the order of the parts.
        "local arms={} for i=1,K do arms[#arms+1]={cond(i),val(i)} end\nItem.x=Item:case(arms)",
        // Branches in another order than the parts.
        "local arms={} for j=0,K-1 do local i=(j*37)%K+1 arms[#arms+1]={cond(i),val(i)} end\nItem.x=Item:case(arms)",
        // Two literals of the same payload type per branch.
        "local arms={} for b=0,K//4-1 do for o=1,2 do local i=4*b+o arms[#arms+1]={Item.identifier.origin:is('k'..i,'k'..(i+2)),val(i)} end end\nItem.x=Item:case(arms)",
        // A binary tree of nested cases.
        "local function range(lo,hi) local t={} for i=lo,hi do t[#t+1]='k'..i end return t end\n\
         local function tree(lo,hi) if lo==hi then return val(lo) end local mid=(lo+hi)//2 return Item:case{{Item.identifier.origin:is(range(lo,mid)),tree(lo,mid)},{Item.identifier.origin:is(range(mid+1,hi)),tree(mid+1,hi)}} end\n\
         Item.x=tree(1,K)",
        // A filter that excludes one part, then the remaining branches.
        "local report=tq.namespace('report')\nreport.Rows=ns.Item:filter(Item.identifier.origin:is_not('k1'))\nlocal F=report.Rows\n\
         local arms={} for i=2,K do arms[#arms+1]={cond(i),val(i)} end\nF:with_namespace(report).x=F:case(arms)",
    ];
    for form in forms {
        assert_eq!(
            Model::new(&[("demo/model.lua", &literal_parts(64, form))], &[]).sites(),
            Vec::<String>::new(),
            "{form}"
        );
    }
}

#[test]
fn check_and_sql_prepare_the_same_wide_lookup_plan() {
    let source = r#"
local ns=tq.namespace('budget');tq.set_default_namespace(ns);tq.use(ns)
ns.Rows=tq.dimension{key=tq.Integer};local D=ns.Rows

D:declare('label',tq.String)
local t=D:materialized_as{database='fixture',table='ITEMS'}
t.ID=D.id.key[1];t.LABEL=D.label;ns.ITEMS=t
D:require_storage{from={ns.ITEMS}}
local output=D:with_namespace(tq.file_namespace('output'))
for i=1,200 do output['c'..i]=D.id.key[1]:inverse(D.id.key[1]+i).label end
return output
"#;
    let model = Model::new(&[("demo/model.lua", source)], &[]);
    assert_eq!(model.rebuild_at(&model.root)["errors"], json!([]));
    for args in [&["check"][..], &["sql", "demo/model.lua"]] {
        let output = model.command(&model.root, args);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(!output.stdout.is_empty());
    }
}

/// Shared SDK argument tables are a DAG. The low instruction budget also
/// bounds the work of an implementation that still expands them eagerly.
#[test]
fn shared_sdk_arguments_stop_at_the_call_and_recover() {
    let source = "local x={}\nfor i=1,18 do x={x,x} end\ntq.one_of(x)\n";
    let good = "local ns=tq.namespace('ok')\nns.D=tq.dimension{key=tq.Integer}\nreturn ns.D\n";
    let model = Model::new(
        &[("a.lua", source), ("b.lua", good)],
        &[("TYPEQL_LUA_INSTRUCTION_BUDGET", "131072")],
    );
    let expected = ["a.lua:3: TypeQL declaration exceeds the byte budget"];
    assert_eq!(model.sites(), expected);
    assert_eq!(model.sites(), expected);
    model.write(
        "a.lua",
        b"local x={string.rep('x',140000)}\nfor i=1,7 do x={x,x} end\npcall(function() tq.one_of(x) end)\n",
    );
    assert_eq!(
        model.sites(),
        ["a.lua:3: TypeQL declaration exceeds the byte budget"]
    );
    model.write("a.lua", b"return tq.use('ok').D\n");
    assert!(model.sites().is_empty());
}

#[test]
fn nominal_dependencies_and_depth_distinguish_references_from_literal_strings() {
    let lua = mlua::Lua::new();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    lua.load(
        r#"
        package.path = ... .. '/lua/?.lua'
        local forced,serial,records=nil,0,{}
        package.loaded['typeql._host']={
          abi=27,array_metatable={},null={},max_formula_depth=3,
          file_access=function(f) return f end,
          file_context=function(f) return f end,
          file_default=function(f) return f end,
          file_use=function(f) return f end,
          file_location=function() return 'a.lua',3 end,
          reference_generation=function() return 1 end,
          node_reference=function()
            if forced then local ref=forced;forced=nil;return ref end
            serial=serial+1;return '@typeql:1:'..serial
          end,
          emit=function(request)
            for _,record in ipairs(request.records) do records[#records+1]=record end
            return true
          end
        }
        local d=require('typeql.runtime.declarations')
        local core=require('typeql.dimensions.core')
        for _,address in ipairs{'@typeql:2:11','@typeql:9:57'} do
          records={}
          local scope=d.begin_nominals()
          forced=address
          d.virtual_dimension{key=core.sets.Integer}
          for _,suffix in ipairs{'',':type',':receiver'} do
            d.value(core.sets.String,'@typeql:2:11'..suffix)
          end
          d.finish_nominals(scope)
          d.flush()
          assert(#records==4)
          for i,suffix in ipairs{'',':type',':receiver'} do
            assert(records[i].name=='value' and records[i].value.value=='@typeql:2:11'..suffix)
          end
          assert(records[4].ref==address and records[4].name=='local_dimension')
        end

        -- Real references in shared arguments and transitive calls still wait.
        records={}
        local scope=d.begin_nominals()
        local root=d.virtual_dimension{key=core.sets.Integer}
        local shared={nested={root}}
        local tuple=d.tuple(shared,shared)
        local result=d.builtin(tuple,{name='upper',location={path='a.lua',line=5}},table.pack(),false)
        d.reference(result)
        d.flush()
        assert(#records==0)
        d.bind_virtual(root,'demo','Root',{path='a.lua',line=6})
        d.finish_nominals(scope)
        d.flush()
        assert(#records==3 and records[1].kind=='dimension' and records[2].name=='tuple')
        for _,value in ipairs(records[2].values) do
          local entry=value.entries['s:nested'].entries['n:1']
          assert(entry.dimension==records[1].ref..':type')
        end
        assert(records[3].kind=='call' and records[3].callee==records[2].ref)

        records={}
        scope=d.begin_nominals()
        local owner=d.virtual_dimension{key=core.sets.Integer}
        d.publish_metric(owner,'copy',d.member(owner,'value'),nil,'a.lua',true)
        d.reference(d.member(owner,'copy'))
        d.flush()
        assert(#records==0)
        d.bind_virtual(owner,'demo','Owner',{path='a.lua',line=8})
        d.finish_nominals(scope)
        d.flush()
        assert(#records==4 and records[1].kind=='dimension' and records[2].kind=='member')
        assert(records[3].kind=='formula' and records[4].receiver==records[3].ref..':receiver')

        -- Text identical to a deep expression's address has no symbolic depth.
        local deep=d.binary(d.unary(d.literal(1),'-'),2,'+')
        local address=d.reference(deep)
        d.literal(address)
        d.literal(address..':type')
        local ok,reason=pcall(d.unary,deep,'-')
        assert(not ok and reason:find('formula nesting depth exceeds 3',1,true))
        d.finish_unit()
        assert(d.reference_counts().address_fields==0)
    "#,
    )
    .call::<()>(sdk.to_str().unwrap())
    .unwrap();
}

#[test]
fn history_factory_retains_the_first_publication_and_distinct_pending_families() {
    let lua = mlua::Lua::new();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let construct = lua
        .create_function(|_, (name, dimension): (String, bool)| {
            Ok(typeql_core::builtin_method_construction(&name, dimension))
        })
        .unwrap();
    let packet = lua
        .load(
            r#"
        local sdk,abi,construct=...
        package.path=sdk..'/lua/?.lua;'..sdk..'/lua/?/init.lua'
        local records,serial={},0
        local function wrap(f) return f end
        package.loaded['typeql._host']={
          abi=abi,array_metatable={},null={},
          file_access=wrap,file_context=wrap,file_default=wrap,file_use=wrap,
          file_location=function() return 'a.lua',3 end,
          reference_generation=function() return 1 end,
          method_construction=construct,
          node_reference=function() serial=serial+1;return '@typeql:1:'..serial end,
          emit=function(request)
            for _,record in ipairs(request.records) do records[#records+1]=record end
            return true
          end
        }
        local tq=require('typeql')
        local d=require('typeql.runtime.declarations')
        local scope=d.begin_nominals()
        local options={id=tq.Integer,revision=tq.Time}
        local S=tq.history(options)
        local T=tq.history(options)
        options.revision=tq.Bool
        local V=S(2)
        V:declare('amount',tq.Number)
        local H=tq.one_of{S('deleted'),V}
        d.flush()
        assert(#records==0)
        d.bind_virtual(H,'events','Items')
        d.bind_virtual(H,'events','Alias')
        local current=H:current()
        d.bind_virtual(tq.one_of{V,T('deleted')},'events','Mixed')
        d.finish_nominals(scope)
        d.flush()
        local first=records[1]
        assert(first.name=='history_family' and first.namespace=='events' and first.object=='Items')
        assert(first.options.entries['s:revision'].dimension['$typeql_builtin']=='Time')
        assert(records[2].family==first.ref and records[2].label.value==2)
        assert(records[3].kind=='field' and records[3].domain==records[2].ref)
        assert(records[4].family==first.ref and records[4].label.value=='deleted')
        assert(records[5].name=='one_of' and records[6].receiver==records[5].ref)
        assert(records[6].name=='current' and records[6].argument_count==0)
        assert(records[7].name=='history_family' and not records[7].object)
        assert(records[8].family==records[7].ref and records[8].family~=first.ref)
        assert(records[9].name=='one_of' and #records==9)
        return require('typeql.json').encode{records=records}
    "#,
        )
        .call::<String>((
            sdk.to_str().unwrap(),
            typeql_lsp::lua_worker::ABI,
            construct,
        ))
        .unwrap();
    serde_json::from_str::<typeql_core::lua_boundary::DeclarationBatch>(&packet).unwrap();
}

/// Inspect the actual records at the worker boundary. No semantics or
/// transport encoding are needed to check order and the snapshot lifetime.
#[test]
fn shared_sdk_arguments_batch_by_bytes_without_splitting_records() {
    let lua = mlua::Lua::new();
    // The safe test VM omits the debug library. Provide only the raw
    // metatable lookup used by the trusted SDK in the worker.
    let debug = lua.create_table().unwrap();
    let metatable = lua
        .create_function(|_, value: mlua::Table| Ok(value.metatable()))
        .unwrap();
    debug.set("getmetatable", metatable).unwrap();
    lua.globals().set("debug", debug).unwrap();
    lua.set_hook(
        mlua::HookTriggers::new().every_nth_instruction(500_000),
        |_, _| Err(mlua::Error::runtime("repeated SDK argument expansion")),
    )
    .unwrap();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    lua.load(
        r#"
        package.path = ... .. '/lua/?.lua'
        local packets,ref={},0
        package.loaded['typeql._host']={
          abi=27,array_metatable={},null={},
          file_access=function(f) return f end,
          file_location=function() return 'a.lua',3 end,
          reference_generation=function() return 1 end,
          node_reference=function() ref=ref+1;return '@typeql:'..ref end,
          emit=function(request) packets[#packets+1]=request;return true end
        }
        local d=require('typeql.runtime.declarations')
        local x={false,0,''}
        local core=require('typeql.dimensions.core')
        local fact=core.recorded_fact(core.sets.Integer,x,false,true)
        d.tuple(x,x,nil,fact)
        x[1]=true
        d.tuple(x)
        d.flush()
        local records=packets[1].records
        for i=1,2 do
          local entries=records[1].values[i].entries
          assert(entries['n:1'].value==false and entries['n:2'].value==0 and entries['n:3'].value=='')
        end
        assert(records[1].values[3].value==require('typeql.json').null)
        assert(not records[1].values[1].dtype and records[1].values[4].dtype)
        assert(records[2].values[1].entries['n:1'].value==true)
        local payload=string.rep('x',500000)
        for i=1,6 do d.literal(payload..i) end
        d.literal(string.rep('y',1100000))
        d.flush()
        assert(#packets==5 and packets[1].builtins)
        for i=2,4 do
          local packet=packets[i]
          assert(not packet.builtins and #packet.records==2)
          for j,record in ipairs(packet.records) do
            assert(record.value.value==payload..((i-2)*2+j))
          end
        end
        assert(#packets[5].records==1 and #packets[5].records[1].value.value==1100000)

        -- Neither keys nor sharing across separate arguments may escape
        -- the record budget. Failed attempts never enter the next batch.
        local big={[string.rep('k',140000)]=false}
        for i=1,6 do big={big,big} end
        local ok,msg=pcall(d.tuple,big,big)
        assert(not ok and msg=='a.lua:3: TypeQL declaration exceeds the byte budget')
        local cycle={}
        cycle[1]=cycle
        d.literal(cycle)
        d.flush()
        assert(#packets==6 and #packets[6].records==1)
        assert(packets[6].records[1].value.entries['n:1'].kind=='unsupported')

        -- A protected metatable name alone does not guarantee a pure
        -- iterator. Even the containing table has observable reads.
        local reads=0
        local nested={setmetatable({},{
          __metatable='TypeQL registry',
          __pairs=function() reads=reads+1;return next,{reads} end
        })}
        d.tuple(nested,nested)
        d.flush()
        assert(reads==2)
        for i,v in ipairs(packets[7].records[1].values) do
          assert(v.entries['n:1'].entries['n:1'].value==i)
        end

        -- Waiting on a nominal must inspect both references without
        -- expanding the DAG on each attempt to drain the queue.
        local scope=d.begin_nominals()
        local tree={d.virtual_dimension{key=core.sets.Integer},d.virtual_dimension{key=core.sets.Integer}}
        for i=1,14 do tree={tree,tree} end
        d.union(tree)
        d.literal(1)
        d.finish_nominals(scope)
        d.flush()
        local batch=packets[8].records
        assert(batch[1].name=='literal' and batch[2].name=='unpublished_dimension')
        assert(batch[3].name=='unpublished_dimension')
        assert(packets[9].records[1].name=='one_of')

        -- Deferred reads in Lua options must reach the host in the same
        -- order across VMs, including sparse indices and named fields.
        local function member(name) return d.member(core.sets.Integer,name) end
        local options={partition_by=member('g'),order_by=member('seq')}
        local lag=d.builtin(member('v'),{name='lag'},table.pack(options),false)
        d.reference(lag)
        local parts={[100]=member('c'),[20]=member('b'),[1]=member('a')}
        for i=12,1,-1 do parts[string.format('key_%02d',i)]=member('part'..i) end
        -- An iterator can yield the same mutable object more than once.
        local dynamic=setmetatable({},{
          __metatable='TypeQL registry',
          __pairs=function()
            local item={0}
            return function()
              item[1]=item[1]+1
              if item[1]==1 then return 'z',item end
              if item[1]==2 then return 'a',item end
            end
          end
        })
        d.tuple(parts,dynamic)
        d.flush()
        local ordered=packets[10].records
        assert(ordered[1].name=='seq' and ordered[2].name=='g' and ordered[3].name=='v')
        assert(ordered[4].method=='lag')
        assert(ordered[5].name=='a' and ordered[6].name=='b' and ordered[7].name=='c')
        for i=1,12 do assert(ordered[i+7].name=='part'..i) end
        local snapshots=ordered[20].values[2].entries
        assert(snapshots['s:z'].entries['n:1'].value==1)
        assert(snapshots['s:a'].entries['n:1'].value==2)

        -- A protected name need not imply a custom iterator. The SDK's
        -- own frozen data also exposes fields in raw table order.
        local mask=setmetatable({__metatable='TypeQL registry'},{
          __index=function() error('metatable lookup must be raw') end
        })
        for _,wrap in ipairs{
          function(t) return setmetatable(t,mask) end,
          function(t) return require('typeql.util').freeze(t,'fields',true) end,
        } do
          local fields={}
          for i=12,1,-1 do fields[string.format('key_%02d',i)]=member('part'..i) end
          d.tuple(wrap(fields))
          d.flush()
          local emitted=packets[#packets].records
          for i=1,12 do assert(emitted[i].name=='part'..i) end
        end
    "#,
    )
    .call::<()>(sdk.to_str().unwrap())
    .unwrap();
}
