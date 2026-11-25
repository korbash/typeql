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
            json!({"library":sdk,"entrypoint":"demo.model"}).to_string(),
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
            .env_remove("TYPEQL_STORE_FILE");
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
    "local tq=require('typeql')\nlocal ns=tq.namespace('probe')\nns.Item=tq.dimension()\n";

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
    assert_eq!(
        single(
            "ns.Item:with_namespace(ns):declare('amount',tq.Number)\nlocal x=ns.Item.amount[2]",
            &[]
        ),
        [format!("demo/model.lua:5: {message}")]
    );
}

/// 4.4: resumes of a coroutine cost little Lua but much time; the time
/// budget stops the module where it runs.
#[test]
fn a_coroutine_loop_exhausts_the_time_budget_where_it_stops() {
    assert_eq!(
        single(
            "local co=coroutine.wrap(function() while true do coroutine.yield() end end) for i=1,1e10 do co() end",
            &[("TYPEQL_LUA_TIME_BUDGET_SECONDS", "1")]
        ),
        ["demo/model.lua:4: Lua execution time budget of 1 s exhausted"]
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
        &[("TYPEQL_LUA_TIME_BUDGET_SECONDS", "600")],
    );
    let mut command = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"));
    command
        .arg("rebuild")
        .current_dir(&model.root)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env("TYPEQL_EDITOR_BRIDGE", "0")
        .env("TYPEQL_LUA_TIME_BUDGET_SECONDS", "600")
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
        ("local x=tq.dimension()\nfor i=1,3000 do x=x|tq.dimension() end\nns.U=x", 5),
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
