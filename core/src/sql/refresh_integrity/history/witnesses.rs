//! Missing objects at a single acceptance cut. Both the admission check
//! and the optional diagnostic read the same physical anti-join. All
//! revisions participate, even superseded, deleted and error states.
use super::*;
use crate::{
    formula::Window,
    history::Domain,
    sql::typed_null,
    storage::bindings::{
        history::{family_links, key_paths, FamilyLink},
        BindingKind, Contract,
    },
    PublishedModel,
};

struct Witness {
    source: Address,
    family: String,
    state: Vec<Column>,
    version: Column,
    probe: Vec<Column>,
    link: FamilyLink,
}

fn sources(
    store: &Store,
    domain: &Domain,
    archive: &Archive,
    waiting: bool,
) -> Result<BTreeMap<String, Vec<Witness>>> {
    let mut groups = BTreeMap::<String, Vec<Witness>>::new();
    for link in family_links(store, domain, waiting)? {
        let columns = |paths: &[Vec<String>]| {
            paths
                .iter()
                .map(|path| archive.column(path))
                .collect::<Result<Vec<_>>>()
        };
        let target = history::family_label(&link.target)
            .ok_or("missing target family label")?
            .to_owned();
        groups.entry(target).or_default().push(Witness {
            source: archive.address.clone(),
            family: history::family_label(&domain.family)
                .ok_or("missing source family label")?
                .to_owned(),
            state: columns(&key_paths(domain)?)?,
            version: archive.column(&["version".into()])?,
            probe: columns(&link.paths)?,
            link,
        });
    }
    Ok(groups)
}

/// One arm per direct field. Keep native types, including for families
/// whose keys and revisions differ. Rank only after unioning the arms.
fn query(witnesses: &[Witness], violation: bool, sql: Dialect) -> Result<String> {
    let mut ctes = Vec::new();
    let mut arms = Vec::new();
    let first = witnesses.first().ok_or("missing witness declaration")?;
    let targets: Vec<_> = first
        .probe
        .iter()
        .enumerate()
        .map(|(i, (_, ty))| (format!("target_{i}"), *ty))
        .collect();
    let families: BTreeMap<_, _> = witnesses.iter().map(|w| (&w.family, &w.state)).collect();
    let state: Vec<_> = families
        .iter()
        .enumerate()
        .flat_map(|(i, (family, key))| {
            key.iter().enumerate().map(move |(j, (name, ty))| {
                let alias = if violation {
                    format!("new_{name}")
                } else if j + 1 == key.len() {
                    format!("revision_{i}")
                } else {
                    format!("key_{i}_{j}")
                };
                (*family, alias, *ty, j)
            })
        })
        .collect();
    for w in witnesses {
        crate::interrupt::check()?;
        let mut output = vec![Sql::text(&w.family).aliased("source")];
        output.extend(state.iter().map(|(family, name, ty, j)| {
            let value = if *family == &w.family {
                read("s", &w.state[*j])
            } else {
                typed_null(*ty)
            };
            value.aliased(name)
        }));
        output.push(Sql::text(&w.link.field).aliased("path"));
        output.extend(
            w.probe
                .iter()
                .zip(&targets)
                .map(|(probe, (name, _))| read("s", probe).aliased(name)),
        );
        let mut arm = Select::new(output);
        arm.from = Some(From::aliased(RelationRef::Table(w.source.scan()), "s"));
        let target = RelationRef::Table(if violation && w.source != w.link.address {
            // The adapter binds an absent archive to an empty relation at
            // this cut. Optional fields with no value create no obligation.
            sql.stage(Stage::At(&w.link.address))
        } else {
            w.link.address.scan()
        });
        let mut filters = vec![Sql::in_list(
            read("s", &w.version),
            w.link.versions.iter().copied().map(Sql::int),
            true,
        )];
        if w.probe.is_empty() {
            filters.push(crate::sql::data_tests::history::missing_unit(
                &mut ctes, &mut arm, &target,
            ));
        } else {
            let keys = w
                .probe
                .iter()
                .zip(&w.link.target_key)
                .map(|(p, k)| JoinKey {
                    probe: read("s", p),
                    column: k.clone(),
                    null_safe: false,
                })
                .collect();
            arm.joins.push(JoinClause::keys(target, "t", keys));
            filters.extend(w.probe.iter().map(|p| read("s", p).is_null(true)));
            filters
                .push(Sql::column("t", &w.link.target_key[0], w.probe[0].1, true).is_null(false));
        }
        arm.clauses.push(Clause::Where(filters));
        arms.push(arm.query());
    }
    ctes.push(("witnesses".into(), Query::union(arms)));
    let mut address = vec![("source".into(), P::Text)];
    address.extend(state.iter().map(|(_, name, ty, _)| (name.clone(), *ty)));
    address.push(("path".into(), P::Text));
    let project = |alias: &str| {
        targets
            .iter()
            .chain(&address)
            .map(|field| read(alias, field).aliased(&field.0))
            .collect::<Vec<_>>()
    };
    let mut ranked = Select::new(project("w"));
    ranked.projection.push(
        Sql::window(
            Some(Window::RowNumber),
            Vec::new(),
            targets.iter().map(|f| read("w", f)).collect(),
            address.iter().map(|f| read("w", f)).collect(),
            false,
        )
        .aliased("ordinal"),
    );
    ranked.from = Some(From::aliased(RelationRef::Cte("witnesses".into()), "w"));
    ctes.push(("ranked".into(), ranked.query()));
    let mut selected = Select::new(project("r"));
    if violation {
        selected
            .projection
            .push(Sql::text("reference has no accepted state").aliased("violation"));
    }
    selected.from = Some(From::aliased(RelationRef::Cte("ranked".into()), "r"));
    selected.clauses.push(Clause::Where(vec![Sql::binary(
        Operator::Equal,
        Sql::column("r", "ordinal", P::Int, false),
        Sql::int(1),
        false,
    )]));
    if !targets.is_empty() {
        selected.clauses.push(Clause::Order(
            targets.iter().map(|f| read("r", f)).collect(),
        ));
    }
    relation::print_for(&ctes, &selected.query(), sql)
}

pub(super) fn required(
    store: &Store,
    domain: &Domain,
    archive: &Archive,
    sql: Dialect,
) -> Result<Vec<Job>> {
    let mut jobs = Vec::new();
    for (_, group) in sources(store, domain, archive, false)? {
        if sql != Dialect::Sqlite {
            return Err(CoreError::UnavailableReference(
                "family references without version 0 require atomic SQLite delivery".into(),
            ));
        }
        let target = &group
            .first()
            .ok_or("missing family reference")?
            .link
            .address;
        jobs.push(Job {
            id: typeql_protocol::refresh::family_reference_id(target),
            role: JobRole::Check,
            sql: query(&group, true, sql)?,
        });
    }
    Ok(jobs)
}

impl PublishedModel {
    /// One diagnostic query per referenced family permitting version 0.
    /// Execute against the same accepted snapshot. Each target key gets
    /// the first (source family, typed key, revision, field) witness.
    pub fn expected_object_queries(&self, dialect: &str) -> Result<Vec<(String, String)>> {
        let dialect = Dialect::try_from(dialect)?;
        self.with_reader(|store| {
            relation::with_interning(|| {
                let mut groups = BTreeMap::<String, Vec<Witness>>::new();
                for (binding, table) in store.published_bindings(BindingKind::Table)? {
                    let Contract::Representation(rep) = &table.contract else {
                        continue;
                    };
                    if !matches!(rep.fill, crate::refresh::Fill::Changes(_)) {
                        continue;
                    }
                    let Some(domain) =
                        history::domain(rep.domain.cell(store)?, &mut store.fetch())?
                            .filter(|d| d.contract.is_some())
                    else {
                        continue;
                    };
                    let table = TestRelation::new(store, &binding, rep)?;
                    let archive = Archive::new(store, &table, super::super::address(rep)?)?;
                    for (target, arms) in sources(store, &domain, &archive, true)? {
                        groups.entry(target).or_default().extend(arms);
                    }
                }
                groups
                    .into_iter()
                    .map(|(family, group)| Ok((family, query(&group, false, dialect)?)))
                    .collect()
            })
        })
    }
}

#[test]
fn admission_probes_complete_selected_keys_in_the_joint_cut() -> Result<()> {
    use crate::semantic_plan::identity::NominalDeclKey;
    use rusqlite::Connection;
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE rows(id,revision,V,a,b);
         CREATE TEMP TABLE _tq_at_main_targets(x,y);
         INSERT INTO rows VALUES(4,4,1,NULL,NULL),(2,8,2,7,'other'),(3,8,1,7,'a'),
            (3,7,-4,7,'a'),(1,8,1,8,'b');
         INSERT INTO _tq_at_main_targets VALUES(8,'b'),(7,'b'),(8,'a');",
    )
    .unwrap();
    let address = |table: &str| Address {
        database: "main".into(),
        table: table.into(),
    };
    let mut arms = [Witness {
        source: address("rows"),
        family: "shop.Items".into(),
        state: vec![("id".into(), P::Int), ("revision".into(), P::Int)],
        version: ("V".into(), P::Int),
        probe: vec![("a".into(), P::Int), ("b".into(), P::Text)],
        link: FamilyLink {
            target: NominalDeclKey {
                namespace: "shop".into(),
                name: "Targets".into(),
            },
            address: address("targets"),
            target_key: vec!["x".into(), "y".into()],
            identity: "targets".into(),
            paths: vec![],
            field: "item".into(),
            versions: vec![1, -4],
        },
    }];
    let sql = relation::with_interning(|| query(&arms, true, Dialect::Sqlite))?;
    let revisions = |sql: &str| {
        db.prepare(&format!("SELECT new_revision FROM ({sql})"))
            .unwrap_or_else(|e| panic!("{e}\n{sql}"))
            .query_map([], |r| r.get::<_, i64>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    assert_eq!(revisions(&sql), [7]);
    db.execute_batch("INSERT INTO _tq_at_main_targets VALUES(7,'a')")
        .unwrap();
    assert!(revisions(&sql).is_empty());
    arms[0].probe.clear();
    arms[0].link.target_key.clear();
    let unit = relation::with_interning(|| query(&arms, true, Dialect::Sqlite))?;
    assert!(revisions(&unit).is_empty());
    db.execute_batch("DELETE FROM _tq_at_main_targets").unwrap();
    assert_eq!(revisions(&unit), [8]);
    Ok(())
}
