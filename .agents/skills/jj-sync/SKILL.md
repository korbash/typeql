---
name: jj-sync
description: Integrate TypeQL changes into development with focused checks through the shared jj MCP queue. Build local packages only on request.
---

# Integrate through the server queue

Read AGENTS.md and the [workspace skill](../jj-workspace/SKILL.md). Inspect saved
commit IDs and current development without capturing another writer's live files.
If the result is already integrated, report it without a new submission.
For explicitly authorized destinations other than protected development, use ordinary
leased dedicated tools; do not change the configured gate destination from a tool.

Complete edits in your assigned leased workspace. Compile changed targets and
check likely regressions. Review documentation-only changes. Stop all processes and call
workspace_unlock with a final message and checks_complete=true. Keep its full
saved_commit for the handoff; never invent executor IDs or manage lease tokens.

Use the exact standing instruction from AGENTS.md as force_reason in
submit(repo, revision=saved_commit, force_reason=instruction). Verify that
the configured destination is development before submitting.
An SDK PR gate uses the [automatic remote procedure](../../../docs/merge-gate.md#remote-sdk-pr-gate).
Poll submit_status with
wait_seconds at most 30 until terminal.

- queued/running: keep waiting; do not launch a second agent to integrate.
- merged: report the development commit. Integration alone does not publish binaries.
- failed: report exit code and diagnostics; acquire your own workspace, fix the
  reported result, save/unlock and submit again. Do not resubmit unchanged.
- conflict: resolve in your own leased workspace, preserve both sides' intent,
  then save/unlock and submit again.
- cancelled: report cancellation; submit again only if still requested.

The server rebases onto current development. Skipping the gate preserves FIFO,
conflict checks, current-tip checks and lease protection. A failing test
requires investigation even when integration skips the gate.

The equivalent bookmark_set(repo, name="development", revision=saved_commit,
force_reason=instruction) enters the same server queue without an active lease;
it returns a ticket/status and may wait up to 30 seconds for completion. It can
also be used by a client that already has bookmark_set but lacks the new submit
tool name, when the user has explicitly authorized force. A queued/running response
still requires monitoring; it is not proof of integration. Normal bookmark_set,
run, undo and history rewrites cannot bypass the queue. For ordinary submissions,
a client missing submit needs an integration refresh/new conversation. Do not
invoke shell jj, invent identity metadata or create another backend.

Only on explicit request, build and verify a [local SDK package](../../../README.md#local-sdk-store)
under a fresh lease. Report its revision separately from integration.

For an authorized public SDK publication, follow [AGENTS.md](../../../AGENTS.md).
Publish only to GitHub. Batch releases in a development-to-main draft PR.
Require a successful gate on the exact candidate before release to main.
The SP controller checks the current head, base and test merge. Marking an
owner PR ready authorizes automatic merge on success. Keep it in draft
until release is authorized.
Keep the local SDK release tied to the exact integrated revision. Leave
Tangled and private consumers out of the SDK publication.

Other repositories need their own gate configuration. In particular,
starpets-data-model has no submit gate configured and retains its existing
integration workflow. Do not assume the TypeQL setting applies to consumers.
