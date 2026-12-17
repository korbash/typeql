// The language server validates descriptors; the extension reads locations only.
#[allow(dead_code)]
#[path = "../../../app/src/descriptor.rs"]
mod contract;
use zed::lsp::{Completion, CompletionKind};
use zed::CodeLabelSpan;
use zed_extension_api::{self as zed, LanguageServerId, Result};

const SERVER_PATH: &str = "bin/typeql";
fn absolute(path: &str) -> bool {
    path.starts_with('/') || path.starts_with('\\') || path.as_bytes().get(1) == Some(&b':')
}

fn server_command(
    root: String,
    library: String,
    suffix: &str,
    mut env: Vec<(String, String)>,
) -> zed::Command {
    env.retain(|(key, _)| !matches!(key.as_str(), "TYPEQL_ROOT" | "TYPEQL_LIBRARY_ROOT"));
    let server = format!("{library}/{SERVER_PATH}{suffix}");
    env.push(("TYPEQL_ROOT".into(), root));
    env.push(("TYPEQL_LIBRARY_ROOT".into(), library));
    zed::Command {
        command: server,
        args: vec!["--stdio".into()],
        env,
    }
}
/// Project and library of `typeql.json` with the overrides of
/// `typeql.local.json`; an error names the file it comes from.
fn locations(
    descriptor: &str,
    local: Option<&str>,
) -> std::result::Result<contract::Locations, (&'static str, String)> {
    let mut config = contract::locations(descriptor).map_err(|e| ("typeql.json", e))?;
    if let Some(local) = local {
        let local = contract::locations(local).map_err(|e| ("typeql.local.json", e))?;
        if local.sdk {
            return Err((
                "typeql.local.json",
                "Declare the SDK dependency in typeql.json, not typeql.local.json".into(),
            ));
        }
        config.project = local.project.or(config.project);
        config.library = local.library.or(config.library);
    }
    Ok(config)
}
#[cfg(test)]
mod tests {
    #[test]
    fn reads_locations_and_leaves_other_members_to_the_language_server() {
        let descriptor = r#"{"project":"../consumer","library":"/sdk",
            "execution":{"max_rows":1e400},"future_section":{"x":[1]}}"#;
        let config = super::locations(descriptor, None).unwrap();
        assert_eq!(config.project.as_deref(), Some("../consumer"));
        assert_eq!(config.library.as_deref(), Some("/sdk"));
        let local = super::locations(descriptor, Some(r#"{"library":"/local","other":1}"#));
        assert_eq!(local.unwrap().library.as_deref(), Some("/local"));
        assert!(super::locations(descriptor, Some(r#"{"sdk":{}}"#)).is_err());
        assert!(super::locations(r#"{"project":7}"#, None).is_err());
    }
    #[test]
    fn launches_only_the_sdk_executable_with_an_empty_tool_path() {
        for suffix in ["", ".exe"] {
            let command = super::server_command(
                "/project".into(),
                "/sdk with spaces".into(),
                suffix,
                vec![("PATH".into(), "".into())],
            );
            assert_eq!(
                command.command,
                format!("/sdk with spaces/bin/typeql{suffix}")
            );
            assert_eq!(command.args, vec!["--stdio"]);
            assert_eq!(
                command.env,
                vec![
                    ("PATH".into(), "".into()),
                    ("TYPEQL_ROOT".into(), "/project".into()),
                    ("TYPEQL_LIBRARY_ROOT".into(), "/sdk with spaces".into())
                ]
            );
        }
    }
}

struct TypeQlExtension;

impl zed::Extension for TypeQlExtension {
    fn new() -> Self {
        Self
    }

    fn language_server_command(
        &mut self,
        _language_server_id: &LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<zed::Command> {
        let env = worktree.shell_env();
        let mut project = ".".to_owned();
        let mut resolved = None;
        for _ in 0..8 {
            let path = format!("{project}/typeql.json");
            let source = worktree.read_text_file(&path)?;
            let local_path = format!("{project}/typeql.local.json");
            let local = worktree.read_text_file(&local_path).ok();
            let config = locations(&source, local.as_deref())
                .map_err(|(file, error)| format!("{project}/{file}: {error}"))?;
            if let Some(next) = config.project.as_deref() {
                project = if absolute(next) {
                    next.replace('\\', "/")
                } else {
                    format!("{project}/{next}")
                };
                continue;
            }
            let root = if absolute(&project) {
                project.clone()
            } else {
                format!("{}/{project}", worktree.root_path())
            };
            let fallback = worktree.which("typeql").and_then(|p| {
                p.replace('\\', "/")
                    .rsplit_once("/bin/")
                    .map(|(root, _)| root.to_owned())
            });
            let library = contract::library(
                config.library.as_deref(),
                worktree
                    .read_text_file(&format!("{project}/lua/typeql/runtime/lsp_request.lua"))
                    .is_ok(),
                env.iter()
                    .find(|(key, _)| key == "TYPEQL_LIBRARY_ROOT")
                    .map(|(_, v)| v.as_str()),
                fallback.as_deref(),
            );
            let library = if absolute(library) {
                library.replace('\\', "/")
            } else {
                format!("{root}/{library}")
            };
            resolved = Some((root.replace('\\', "/"), library.replace('\\', "/")));
            break;
        }
        let (root, library) = resolved.ok_or("typeql.json project redirects form a cycle")?;

        // This extension is WASM. cfg!(windows) would describe its compilation
        // target, not the OS on which Zed is actually running.
        let suffix = if matches!(zed::current_platform().0, zed::Os::Windows) {
            ".exe"
        } else {
            ""
        };
        Ok(server_command(root, library, suffix, env))
    }

    fn label_for_completion(
        &self,
        _language_server_id: &LanguageServerId,
        completion: Completion,
    ) -> Option<zed::CodeLabel> {
        let highlight = match completion.kind? {
            CompletionKind::Field | CompletionKind::Property => "property",
            CompletionKind::Function | CompletionKind::Method => "function",
            _ => return None,
        };
        let label_length = completion.label.len();
        let label = CodeLabelSpan::literal(completion.label, Some(highlight.to_string()));
        let spans = if let Some(detail) = completion.detail {
            vec![
                label,
                CodeLabelSpan::literal("  ", None),
                CodeLabelSpan::literal(detail, Some("type".to_string())),
            ]
        } else {
            vec![label]
        };
        Some(zed::CodeLabel {
            code: String::new(),
            spans,
            filter_range: (0..label_length).into(),
        })
    }
}

zed::register_extension!(TypeQlExtension);
