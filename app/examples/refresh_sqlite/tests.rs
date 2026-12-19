use super::*;

mod states;

// Exercise the real two-process boundary (a new SQLite connection per call).
// SQL here is a small independent fixture for the transport of typed patches.
struct Fixture(Settings);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.path.with_extension("coordinator.sqlite"));
        let _ = std::fs::remove_file(&self.0.path);
        let _ = std::fs::remove_file(self.0.raw.as_ref().unwrap());
    }
}

fn address(database: &str, name: &str) -> Address {
    Address {
        database: database.into(),
        table: name.into(),
    }
}

fn slot(name: &str) -> Slot {
    Slot {
        name: name.into(),
        ty: "int".into(),
        nullable: name != "ID",
        formula: name.into(),
    }
}

impl Fixture {
    fn new() -> Result<Self> {
        let id = uuid::Uuid::new_v4().simple();
        let base = env::temp_dir();
        let s = Settings {
            paused_at: None,
            approvals: None,
            path: base.join(format!("typeql-{id}.db")),
            raw: Some(base.join(format!("typeql-{id}-raw.db"))),
            registry: address("raw", "BATCHES"),
            scope: AccessScope {
                connection: "fixture".into(),
                role: "writer".into(),
                policy: "all".into(),
            },
            fail: None,
            coordinated: false,
        };
        let f = Self(s);
        f.source()?;
        Ok(f)
    }
    fn source(&self) -> Result<Connection> {
        Ok(Connection::open(self.0.raw.as_ref().unwrap())?)
    }
    fn current(&self) -> Result<Connection> {
        Ok(Connection::open(&self.0.path)?)
    }
    fn plan(&self) -> RefreshPlan {
        let input = address("raw", "EVENTS");
        let target = "shop.T".to_owned();
        let mut p = RefreshPlan {
            version: VERSION,
            plan_id: String::new(),
            compiler: "test".into(),
            request: RefreshRequest {
                target: target.clone(),
                scope: Some(self.0.scope.clone()),
                dialect: "sqlite".into(),
                full: false,
                reset: false,
                discovery: None,
            },
            definition: Definition {
                target,
                on_schema_change: SchemaPolicy::Compatible,
                view: false,
                refresh_semantics: None,
                history: None,
                address: address("dwh", "T"),
                key: vec!["ID".into()],
                fixed_key_role: None,
                key_proof: None,
                single_row: None,
                domain: "test".into(),
                slots: vec![slot("ID"), slot("V")],
                contract: "test".into(),
                catalogs: Default::default(),
                input: Some(input.clone()),
                mode: Mode::Ingest,
                every: None,
                max_lag: None,
            },
            mode: Mode::Ingest,
            action: Action::Ingest,
            view_query: None,
            view_check: None,
            read_strategy: ReadStrategy::Automatic,
            input_issue: None,
            potential_aliases: vec![],
            schema_changes: vec![],
            reads: vec![input],
            check_reads: vec![],
            read_equations: vec![],
            order_independent: false,
            migration: Migration::default(),
            schedule: None,
            jobs: vec![],
            diagnostics: vec![],
            estimates: Estimates::default(),
        };
        p.seal();
        p
    }
    fn discover(&self, mut plan: RefreshPlan) -> Result<Discovery> {
        plan.seal();
        let AdapterResponse::Discovered(d) = self.0.run(AdapterRequest::Discover(plan))? else {
            panic!()
        };
        Ok(d)
    }
    fn execute(&self, plan: RefreshPlan) -> Result<RefreshReceipt> {
        let AdapterResponse::Published(r) = self.0.run(AdapterRequest::Execute(plan))? else {
            panic!()
        };
        Ok(r)
    }
}
