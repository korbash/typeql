# Zed extension

Build SDK release artifacts with `cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- zed`
from the SDK root (install Rust target wasm32-wasip2 first). Install this directory
as a development extension. Open any independent consumer with typeql.json.

The extension chooses bin/typeql[.exe] under the descriptor's library, local
library override, or installed typeql on PATH. It starts --stdio with the same
project/library roots as the CLI. No shared parent or source Cargo target path
is required. Updating matching binaries on disk does not require automated
interaction with Zed's UI.
