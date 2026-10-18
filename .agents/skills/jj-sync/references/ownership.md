# Workspace ownership

The shared MCP now owns persistent task leases. Use the adjacent
[jj-workspace skill](../../jj-workspace/SKILL.md) for acquisition, external
activity, completion and recovery. The old local SQLite registry is historical;
its retained active assignment was imported as a protected legacy reservation.
Do not create new claims or copy tokens. Service operations and migration records
are in `$HOME/.local/share/jj-mcp/README.md`.
