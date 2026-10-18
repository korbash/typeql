# Jujutsu version control and parallel work

## Shared MCP

Use the MCP server `jj` for Jujutsu version-control operations. All Codex sessions
connect to the same HTTP endpoint, http://127.0.0.1:8765/mcp. Never launch another
jujutsu-mcp or proxy, register a stdio duplicate, or alter the shared service/config.

Do not invoke git or jj through shell commands, scripts, other MCP servers, or
libraries to bypass this policy. Use dedicated jj MCP tools first; use its `run`
tool only for a necessary Jujutsu operation without a dedicated tool, with explicit
arguments and an explicit absolute `repo` path. File editing and builds/tests may
use normal tools, within the assigned workspace.

If jj MCP is unavailable, stop version-control operations and report the problem.
Do not fall back to CLI or start a replacement server. Existing user instructions
take precedence over these defaults.

## Repository and task assignment

These rules apply to Jujutsu repositories. Do not initialize/migrate an existing
Git repository merely because this MCP is configured globally. If the user has
requested Jujutsu for that repository, the coordinator may initialize it through
`jj.run`; preserve existing files, history, index and uncommitted user changes.
For a Git-only repository without that authorization, report that Jujutsu setup
is needed before performing version-control writes.

For every parallel task, the coordinator assigns:
- ROLE: worker or coordinator
- TASK_ID: a unique task identifier
- WORKSPACE: the absolute path of a dedicated Jujutsu workspace
- CHANGE_ID: the full change ID prepared for this task
- BASE_COMMIT_ID: the immutable commit used as the task base
- SESSION_ID: the unique session or assignment identifier in the local registry
- REGISTRY_REPO: the canonical absolute primary repository path for the registry
- LEASE_TOKEN: the token reserved for this assignment before provisioning

Workers must obtain this assignment before editing. A worker may not appoint
itself coordinator. For a single-agent task, the primary agent is the coordinator
and should provision a dedicated task workspace before implementing changes.

One active writer owns each workspace/change. Never let multiple agents edit the
same workspace, even if they intend to touch different files. Pass exactly the
assigned WORKSPACE as `repo` in every worker MCP call. Set the editing and test
working directory to that workspace; an MCP workspace creation does not switch
Zed's project or the agent's working directory. Do not use tools that remain
bound to the original project to edit files there.

## Local ownership registry

Before provisioning or assigning a workspace, reserve it with
`~/.local/bin/jj-workspace-owner claim`. The shared registry is outside this
repository at `~/.local/state/jj-workspace-owner/registry.sqlite3` (or under
`XDG_STATE_HOME` when configured). Every session must use the same state location
and the same canonical absolute primary repository path as `--repo`, including
workers in sibling workspaces. Test database overrides must not be used for real
assignments. This registry is a local coordination helper, not a Jujutsu backend;
all version-control operations still use the shared jj MCP.

`claim` requires `--repo`, `--workspace`, `--session`, `--task`, `--role` and
`--base` (full commit ID). Use a unique session identifier and retain its returned
lease token. SQLite transactions reject competing claims for the same canonical
workspace, the same bound change within a repository, or a second coordinator in
the repository. After MCP provisioning and `status`/`log @` validation, record
the full change ID with `bind --token TOKEN --change CHANGE_ID` before editing.
Pass workers `REGISTRY_REPO` and `LEASE_TOKEN` alongside their task assignment.

At handoff, use `freeze --token TOKEN --commit COMMIT_ID` after the final
snapshot and checks. The coordinator records verified integration with
`integrate --token COORDINATOR_TOKEN --lease WORKER_TOKEN --commit FROZEN_COMMIT
--target INTEGRATED_COMMIT`, then `release --token WORKER_TOKEN` once workspace
processes have stopped and its disposition is settled. The coordinator uses the
same sequence for its own lease after completing integration. Release changes
registry ownership only; it does not delete files, move bookmarks or authorize
workspace deletion. An unbound reservation may also be released if provisioning
failed and no agent can still be using it.

List current ownership with `jj-workspace-owner list --repo PRIMARY_REPO`.
Leases never expire or transfer automatically. An interrupted session keeps its
reservation until explicit reconciliation; a frozen handoff retains ownership.
Existing unregistered workspaces are not assumed to be free. Verify their owner
and saved work before adopting them. A registry conflict, missing helper or lost
assignment stops new writes; do not bypass it with a different database, repo
alias or direct metadata edits. The registry coordinates cooperating sessions;
it does not enforce an OS-level ACL on MCP tools or filesystem writes.

At startup, use `status` and `log` with revisions `@` to verify the current change
matches CHANGE_ID and is not divergent. Preserve pre-existing user/unassigned
changes; do not silently incorporate them into a task or publish them.

## Worker protocol

Workers use `status`, `log`, `show`, `diff`, `op_log`, and `describe` only. Keep all
task edits in the assigned change. Use `describe` with the explicit assigned
CHANGE_ID to maintain a clear description; Jujutsu snapshots files automatically,
so a Git-style commit or `jj commit` is not required for a checkpoint.

Do not change bookmarks, create/edit other changes, rebase, squash, split, restore,
abandon, undo, fetch or push. Do not use `run`. Do not edit .jj/.git metadata or
other workspaces. Do not follow an unexpected current change by editing it.

If ownership, change ID, workspace freshness or repository state is unexpected,
stop writes and ask the coordinator to resolve it. Do not run global recovery.
Jujutsu may snapshot even during status/log/diff, so inspect your own workspace.

Before handoff:
1. Finish file edits and run appropriate tests in WORKSPACE.
2. Update the assigned change description through `describe`.
3. Call `status`, then inspect `diff` and `log` for the assigned change.
4. Freeze the registry lease with the final commit ID; report TASK_ID, WORKSPACE,
   REGISTRY_REPO, LEASE_TOKEN, full change_id and commit_id, tests and conflicts.
5. Freeze the workspace/change after handoff until the coordinator reassigns it.

## Coordinator protocol

Only one coordinator integrates a repository at a time. Determine the integration
bookmark and base explicitly; do not assume its name is main or master.

Provision a unique workspace via `run` with arguments:
`["workspace", "add", "--name", TASK_ID, "--revision", BASE_COMMIT_ID, WORKSPACE]`.
Use the parent repository as `repo`. Then inspect the new workspace with `log @`
and record its full change ID. Keep task workspaces outside the source tree, in a
separate sibling workspace directory. Assign the workspace before starting work.

Integrate only handed-off, frozen task changes. Inspect the reported immutable
commit IDs and diffs. Combine changes with dedicated tools, resolve conflicts in
the integration workspace, run tests, and update the integration bookmark only
after verification. Coordinate before rewriting changes that active workers may
depend on. Never use broad revsets or undo to repair another agent's active work.
Push only when the user's task authorizes publishing; never push automatically
merely because a worker completed. Do not remove workspaces without authorization.

The shared MCP serializes individual writes per workspace. It does not reserve
files, enforce roles, or lock an entire multi-step workflow. Workspace/change
ownership and a single coordinator are mandatory even with one backend process.

Service operations and recovery are documented in
$HOME/.local/share/jj-mcp/README.md; do not restart a healthy shared service
while other agents are working.

# TypeQL SDK

This is an independent SDK repository. All relative paths below are relative to
this root. It has no required parent repository or consumer checkout.

- lua/typeql: public Lua API and minimal bridges to the Rust engine.
- core: Rust semantic engine; app: Rust CLI, LSP and production HTTP.
- lua/typeql/runtime: SDK runtime bridges only; general algorithms and command policy live in Rust.
- web: Angular and its build/browser test tooling. Node is never a backend runtime.
- bin: generated launchers; sdk.json: compatibility and distribution contract.
- spec/examples: independent SDK models and tests.

Do not add private consumer models, credentials, reports or tests to this public
repository. Do not add Python. Database introspection/code generation is outside
this migration. Tangled is the publication target; do not push to GitHub.

Build with cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- build. Lua source edits
are read directly. Rebuild Rust explicitly. Run the same tool with check for
Rust/Lua/SQL checks; npm --prefix web test and test:e2e for frontend work.
External consumer regressions are explicitly selected, never normal test inputs.

After changes to core, app, lua/typeql/lsp, Lua runtime bridges, editor or build configuration,
run make zed-check (or typeql-dev zed) in the assigned task workspace. Install
matching bin/typeql, bin/typeql-check, lua/typeql/_native.so (Windows .dll),
editors/zed/extension.wasm into the actual integrated SDK only after source hashes
match. The release LSP under app/target/release must also be current for source
checks. Never restart user services, reload Zed or perform editor UI checks.
Documentation-only changes need no rebuild. Do not copy binaries into a parent.

For installed SDKs, do not silently rebuild Angular or mutate the installation.
Consumer credentials, logs and previews belong to each consumer. A local library
in typeql.local.json explicitly overrides the consumer's pinned typeql.lock.
Keep executable/Lua/native/Angular compatibility metadata coherent.
