# Lua and Rust responsibilities

TypeQL's Lua code is the language adapter. User model and query modules are Lua
programs: they may import modules, call other Lua functions and assemble symbolic
formulas. Rust never executes those functions. After construction, Rust owns set
algebra, applicability, type inference, formula transformations, dependencies,
reverse recovery and SQL compilation.

## Remaining runtime modules

Every module under `lua/typeql/` belongs to one of the following adapter roles.
The files remain separate where they have distinct callers or lifetimes.

Lua may reject malformed declaration tables or invalid handles and turn native
status flags into API errors. These adapter checks do not derive types or walk
query dependencies; the semantic decisions and records belong to Rust.

| Modules | Reason for Lua | Rust boundary |
| --- | --- | --- |
| `init`, `project` | Public constructors, module registries, invoking user formula callbacks and associating Lua declarations with a project. | Metric creation, schema inference, storage validation and reverse binding use native requests. |
| `metric`, `dimensions/core`, `dimensions/schema` | Metatables, overloaded Lua syntax, argument tables, formula composition, declaration callbacks, handles and lexical import interfaces. Folding a user list into symbolic union/product/formula nodes constructs a declaration; the Rust engine performs each set operation. | Types, narrowing, applicability, row operations, public members, grouping, identity references and catalog lookup/validation are native. |
| `dimensions/scope`, `function_metadata` | Only the executing Lua program can supply locals, upvalues, closure identity, function parameters and declaration positions. | Scope supplies declaration IDs and priority metadata; Rust resolves applicable candidates. |
| `dimensions/set`, `dimensions/builtins`, `dimensions/temporal`, `types`, `result_type` | Lua dimension handles, builtin names, aliases, operator overloads and conversion of native type keys back to handles. | Set inclusion/equality/emptiness, literal predicates, temporal precision, storage capabilities and result inference are Rust operations. |
| `ast`, `graph`, `model_reference` | Stable native IDs must be associated with actual Lua objects. The adapter pins referenced callbacks/handles, marshals tables and supplies exported result names. | Typed formula nodes live in the Rust arena; Rust closes dependencies and registered plans. |
| `fields`, `contract`, `util` | Normalize the supported Lua table forms, capture declaration metadata, freeze public tables, pack varargs and keep weak object state. | These helpers do not infer types, resolve dependencies or render SQL. |
| `namespaces` | Lua module exports, namespace handles, ordinary import tables, closures and declaration provenance. | Namespace inheritance and applicable declaration precedence are calculated in Rust. |
| `native`, `json`, `lsp/protocol` | Load the native Lua module and marshal data; serialize external JSON and frame worker messages. | The native boundary has one direct table entry point. JSON text remains an external serialization format. |
| `compiler`, `conformance`, `ir`, `reverse` | Wrap native results in the public Lua API and translate IDs to handles. Reverse recovery may invoke an explicitly supplied Lua builder. | Compilation, storage comparisons, IR structure and inverse analysis are native. |
| `inspection`, `inspection_expression`, `inspection_graph`, `inspection_registry`, `relationship_graph`, `presentation` | Describe original Lua declarations, format their symbolic source notation, attach links/comments and map exported paths to UI cards. Bounded structure/lineage walks describe existing objects for display; they do not drive compilation or query dependency resolution. | Compact type presentation, equivalent graph nodes, set closure, lattice reduction, applicability and nearest types are calculated in Rust. |
| `interaction`, `explorer`, `preview` | Invoke ordinary Lua functions, normalize interactive arguments, generate Lua examples and write/share preview artifacts. | SQL and semantic inspection are obtained from the native engine; Lua does not evaluate the query. |
| `lsp/session`, `lsp/evaluator` | Load draft Lua buffers in isolated environments, instrument lexical probes and invoke Lua chunks/closures at the actual source location. | Rust owns parsing, worker generation invalidation and semantic queries. |
| `lsp/completion`, `lsp/hover`, `lsp/definition` | Map runtime Lua handles, lexical names and declaration locations into editor responses. | Applicability and inferred types come from the same native APIs used by model code and the web. |

## Canonical core data

- `catalog::Metric` is the only persistent metric record. Dependency traversal
  reads its current parents, fields, source and unused origins; it has no second
  metric registry. Creation accepts one draft with parent IDs; Rust derives
  nullability and unused origins from current catalog records.
- `sources::Registry` stores one source body per semantic key. Metrics and nested
  sources refer to IDs; runtime handles and semantic keys are indexes. Extra
  declaration metadata belongs to that body. SQL graph closure expands the same
  records used by dependency traversal. Dimension storage bindings are separate
  associations between a dimension and a plan/identity, not source copies.
- `formula::Expression` is a tagged Rust enum with typed fields. The persistent
  arena and closed formula graphs store those variants, not arbitrary `Value`
  maps. Unknown variants/fields and malformed reference types are rejected.
- `Expression::map_links` defines the traversal shared by arena reachability,
  expression transformations and SQL dependency walks. Literal values are data;
  expression references, case branches, named fields and source dimensions are
  visited as links. SQL explicitly excludes links that belong to another scope
  or are presentation metadata.
- Builtin method descriptions and applicability live in `operations.rs`. Lua
  stores executable wrappers. It supplies no independent list of applicable
  operators, temporal methods or common/specific method classifications.
- JSON-like `Value` requests and responses still exist at serialization and
  dispatch boundaries. Lowering builders can construct transport nodes before
  interning them; persistent formula storage validates and types them.

## Changes made by the boundary audit

The audit moved compact type-name search, duplicate metric dependency storage,
builtin descriptors, persistent formula typing/traversal, equivalent graph-node
selection, public member ownership, catalog lookup/validation and remaining
identity/support/alignment and group-key validation/nullability decisions into Rust. It also removed the unused
comment-annotation parser and the duplicate native JSON-string entry point.

New semantic algorithms belong in Rust. Lua additions should be justified by a
Lua runtime object, declaration/formula construction, table serialization,
lexical scope, or presentation of Lua source/provenance. Arbitrary Lua execution
must stay on the adapter side of this boundary.
