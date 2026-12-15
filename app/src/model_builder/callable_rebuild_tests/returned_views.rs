//! Count module table operations on published readers, separate from the rebuild.
use super::*;
use typeql_core::PublishedModel;

fn publish(project: &mut Project) -> PublishedModel {
    let builder = project.model();
    builder.wait(|| false).unwrap();
    builder.host.published().unwrap()
}

fn measure<T>(read: impl FnOnce() -> T, scans: u64, lookups: u64, decodes: u64) -> T {
    let work = WorkCounters::default();
    let _scope = work.enter();
    let result = read();
    let counts = [
        work.count(WorkKind::ModuleScans),
        work.count(WorkKind::ModuleLookups),
        work.count(WorkKind::ModuleDecodes),
    ];
    eprintln!(
        "module_scans={} module_lookups={} module_decodes={}",
        counts[0], counts[1], counts[2]
    );
    assert_eq!(counts, [scans, lookups, decodes]);
    result
}

fn compile(model: &PublishedModel, path: &str) -> Result<(), typeql_core::CoreError> {
    model
        .explorer(ExplorerRequest::Compile(DisplayRequest {
            selector: DisplayTarget::File { path: path.into() },
            scope: None,
            max_lag: None,
        }))
        .map(|_| ())
}

#[test]
fn check_reads_each_module_once_regardless_of_returned_view_count() {
    let mut project = Project::new();
    project.write("base.lua", Some("return true"));
    let mut written = 0;
    for views in [1, 5, 10, 256] {
        for i in written..views {
            project.write(&format!("views/{i}.lua"), Some("return tq.Unit"));
        }
        written = views;
        let model = publish(&mut project);
        eprintln!("views={views} modules={}", views + 1);
        let parses = typeql_protocol::lua::ParseWork::default();
        let diagnostics = {
            let _scope = parses.enter();
            measure(|| model.checked_diagnostics(None).unwrap(), 1, 0, views + 1)
        };
        // Even a memoized query needs its own file's return position.
        assert_eq!(parses.count() - parses.token_requests(), views);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let path = crate::platform::normalized(&project.root.join("views/0.lua"));
        let errors = measure(|| model.checked_diagnostics(Some(&path)).unwrap(), 0, 1, 1);
        assert!(errors.is_empty(), "{errors:?}");
        let (source, errors) = measure(|| model.document_diagnostics(&path).unwrap(), 0, 1, 1);
        assert!(source.model && errors.is_empty());
        measure(|| compile(&model, &path).unwrap(), 0, 1, 1);
    }
}

#[test]
fn checking_a_clean_view_among_failed_modules_matches_a_cold_build() {
    fn snapshot(warm: bool) -> String {
        let mut project = Project::new();
        project.write("project.lua", Some("return tq.Unit"));
        if warm {
            assert!(publish(&mut project)
                .checked_diagnostics(None)
                .unwrap()
                .is_empty());
        }
        // Lua level 0 keeps a truncated temporary directory out of the message.
        // The diagnostic location still identifies the failing module.
        for i in 0..32 {
            project.write(
                &format!("failed{i}.lua"),
                Some(&format!("error('abort {i}', 0)")),
            );
        }
        let model = publish(&mut project);
        let (source, errors) = measure(
            || model.document_diagnostics("project.lua").unwrap(),
            0,
            1,
            1,
        );
        assert!(source.model && errors.is_empty());
        let all = measure(|| model.checked_diagnostics(None).unwrap(), 1, 0, 33);
        assert_eq!(all.len(), 32, "{all:?}");
        let one = model.checked_diagnostics(Some("failed0.lua")).unwrap();
        assert_eq!(one.len(), 1);
        assert!(one[0].message.contains("abort 0"));
        assert!(all.contains(&one[0]));
        serde_json::to_string(&all)
            .unwrap()
            .replace(&crate::platform::normalized(&project.root), "ROOT")
    }
    assert_eq!(snapshot(true), snapshot(false));
}

#[test]
fn module_reads_use_canonical_paths_and_the_pinned_revision() {
    let mut project = Project::new();
    let path = "nested/a.b%2E.lua";
    let absolute = crate::platform::normalized(&project.root.join(path));
    project.write(path, Some("return tq.Unit"));
    project.write("nested/a/b%2E.lua", Some("return true"));
    project.write("nested/a.b..lua", Some("return true"));
    let before = publish(&mut project);
    let prefixed = format!("@{absolute}");
    for alias in [path, "./nested/a.b%2E.lua", r"nested\a.b%2E.lua", &prefixed] {
        measure(|| compile(&before, alias).unwrap(), 0, 1, 1);
    }
    // Stripping the extension gives the same lookup key, but a different path.
    assert!(measure(|| compile(&before, "nested/a.b%2E"), 0, 1, 1).is_err());
    assert!(measure(|| compile(&before, "absent.lua"), 0, 1, 0).is_err());

    project.write(path, Some("local x ="));
    let broken = publish(&mut project);
    let (source, errors) = measure(|| broken.document_diagnostics(&absolute).unwrap(), 0, 1, 1);
    assert!(source.model && !source.syntax.is_empty() && !errors.is_empty());
    let targeted = measure(|| broken.checked_diagnostics(Some(path)).unwrap(), 0, 1, 1);
    let alias = absolute.replace('/', "\\");
    let windows = measure(
        || broken.checked_diagnostics(Some(&alias)).unwrap(),
        0,
        1,
        1,
    );
    let all = measure(|| broken.checked_diagnostics(None).unwrap(), 1, 0, 3);
    assert_eq!(targeted, all);
    assert_eq!(windows, all);
    assert_eq!(targeted.len(), errors.len());
    let failure = measure(|| compile(&broken, path).unwrap_err(), 0, 1, 1);
    assert!(failure.to_string().contains(&source.syntax[0].message));
    compile(&before, path).unwrap();

    project.write(path, None);
    let deleted = publish(&mut project);
    assert!(measure(|| compile(&deleted, path), 0, 1, 0).is_err());
    compile(&before, path).unwrap();
}
