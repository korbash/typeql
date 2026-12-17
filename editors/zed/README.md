# Zed extension

From the source SDK root, install the WebAssembly target and build both the
release executables and the extension.

```sh
rustup target add wasm32-wasip2
cargo run --manifest-path tools/typeql-dev/Cargo.toml -- zed
```

For a build with an embedded revision, prepare the Angular assets first.
See the [build instructions](../../README.md#build-from-source).
The packaged SDK already includes `extension.toml` and `extension.wasm`.

In Zed, run `zed: install dev extension` and select `editors/zed`. Open the
consumer directory containing `typeql.json` as the project. Set Lua's
`language_servers` to `["typeql-lsp"]` in `.zed/settings.json` as in the
[SDK settings](../../.zed/settings.json).

The [extension](src/lib.rs) follows `project` redirects and resolves the
library using the [shared descriptor rules](../../app/src/descriptor.rs).
The first available choice wins.

1. `library` in `typeql.local.json`, then `library` in `typeql.json`.
2. The resolved project itself if it contains the SDK Lua runtime.
3. `TYPEQL_LIBRARY_ROOT` from the worktree shell.
4. The SDK containing `bin/typeql` on the worktree's `PATH`.

A relative library path is resolved from the final project directory. With
no selection the extension looks in that directory. It starts the selected
`bin/typeql` (`bin/typeql.exe` on Windows) with `--stdio` and passes
`TYPEQL_ROOT` and `TYPEQL_LIBRARY_ROOT`. Run `typeql doctor` in the same project
with the same SDK on `PATH` to check both roots and the active pin.
The extension reads only `project`, `library` and whether `sdk` is present;
the language server and the CLI validate the whole descriptor, so a new section
never stops the extension from starting them.
See [consumer configuration](../../README.md#consumer-configuration).
