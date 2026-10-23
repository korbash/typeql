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
#[cfg(test)]
mod tests {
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
            let mut config: serde_json::Value =
                contract::parse(&source).map_err(|error| format!("{path}: {error}"))?;
            let local_path = format!("{project}/typeql.local.json");
            if let Ok(source) = worktree.read_text_file(&local_path) {
                let local: serde_json::Value =
                    contract::parse(&source).map_err(|error| format!("{local_path}: {error}"))?;
                if local.get("sdk").is_some() {
                    return Err(
                        "Declare the SDK dependency in typeql.json, not typeql.local.json".into(),
                    );
                }
                for key in ["project", "library", "entrypoint"] {
                    if let Some(value) = local.get(key).filter(|v| !v.is_null()) {
                        config[key] = value.clone();
                    }
                }
            }
            if let Some(next) = config["project"].as_str() {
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
                config["library"].as_str(),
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
