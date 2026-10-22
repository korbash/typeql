rockspec_format = "3.0"

package = "typeql"
version = "scm-1"

source = {
  url = "git+https://tangled.org/korbash.tngl.sh/typeql.git",
}

description = {
  summary = "Metric-oriented analytical query language embedded in Lua",
  detailed = [[
TypeQL models analytical values as result[source] metrics, preserves semantic
functional dependencies, and compiles immutable Lua expressions to Snowflake
SQL. This rock provides the Lua/native API subset. Install the complete TypeQL SDK
for CLI, LSP, Explorer and syntax-aware tooling.
  ]],
  homepage = "https://tangled.org/korbash.tngl.sh/typeql",
  license = "Unspecified",
}

dependencies = {
  "lua >= 5.4, < 5.5",
}

build = {
  type = "command",
  build_command = "cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- native",
  platforms = {
    windows = {
      install = {
        lib = { ["typeql._native"] = "lua/typeql/_native.dll" },
      },
    },
  },
  install = {
    lib = { ["typeql._native"] = "lua/typeql/_native.so" },
    lua = {
    ["typeql.native"] = "lua/typeql/native.lua",
    ["typeql.runtime.run"] = "lua/typeql/runtime/run.lua",
    ["typeql.runtime.cli_worker"] = "lua/typeql/runtime/cli_worker.lua",
    ["typeql.runtime.definitions"] = "lua/typeql/runtime/definitions.lua",
    ["typeql.runtime.lsp_request"] = "lua/typeql/runtime/lsp_request.lua",
    ["typeql.runtime.lsp_worker"] = "lua/typeql/runtime/lsp_worker.lua",
    ["typeql.paths"] = "lua/typeql/paths.lua",
    ["typeql.graph"] = "lua/typeql/graph.lua",
    ["typeql.ast"] = "lua/typeql/ast.lua",
    ["typeql.namespaces"] = "lua/typeql/namespaces.lua",
    ["typeql.explorer"] = "lua/typeql/explorer.lua",
    ["typeql"] = "lua/typeql/init.lua",
    ["typeql.compiler"] = "lua/typeql/compiler.lua",
    ["typeql.dimensions.builtins"] = "lua/typeql/dimensions/builtins.lua",
    ["typeql.dimensions.temporal"] = "lua/typeql/dimensions/temporal.lua",
    ["typeql.dimensions.schema"] = "lua/typeql/dimensions/schema.lua",
    ["typeql.dimensions.core"] = "lua/typeql/dimensions/core.lua",
    ["typeql.dimensions.set"] = "lua/typeql/dimensions/set.lua",
    ["typeql.dimensions.scope"] = "lua/typeql/dimensions/scope.lua",
    ["typeql.inspection_expression"] = "lua/typeql/inspection_expression.lua",
    ["typeql.lsp.definition"] = "lua/typeql/lsp/definition.lua",
    ["typeql.inspection"] = "lua/typeql/inspection.lua",
    ["typeql.function_metadata"] = "lua/typeql/function_metadata.lua",
    ["typeql.inspection_graph"] = "lua/typeql/inspection_graph.lua",
    ["typeql.inspection_registry"] = "lua/typeql/inspection_registry.lua",
    ["typeql.relationship_graph"] = "lua/typeql/relationship_graph.lua",
    ["typeql.interaction"] = "lua/typeql/interaction.lua",
    ["typeql.presentation"] = "lua/typeql/presentation.lua",
    ["typeql.query_document"] = "lua/typeql/query_document.lua",
    ["typeql.fields"] = "lua/typeql/fields.lua",
    ["typeql.conformance"] = "lua/typeql/conformance.lua",
    ["typeql.ir"] = "lua/typeql/ir.lua",
    ["typeql.json"] = "lua/typeql/json.lua",
    ["typeql.lsp.completion"] = "lua/typeql/lsp/completion.lua",
    ["typeql.lsp.evaluator"] = "lua/typeql/lsp/evaluator.lua",
    ["typeql.lsp.hover"] = "lua/typeql/lsp/hover.lua",
    ["typeql.lsp.sandbox"] = "lua/typeql/lsp/sandbox.lua",
    ["typeql.lsp.session"] = "lua/typeql/lsp/session.lua",
    ["typeql.lsp.protocol"] = "lua/typeql/lsp/protocol.lua",
    ["typeql.metric"] = "lua/typeql/metric.lua",
    ["typeql.contract"] = "lua/typeql/contract.lua",
    ["typeql.model_reference"] = "lua/typeql/model_reference.lua",
    ["typeql.project"] = "lua/typeql/project.lua",
    ["typeql.result_type"] = "lua/typeql/result_type.lua",
    ["typeql.reverse"] = "lua/typeql/reverse.lua",
    ["typeql.types"] = "lua/typeql/types.lua",
    ["typeql.util"] = "lua/typeql/util.lua",
    },
  },
}
