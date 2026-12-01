#!/usr/bin/env bash
# Source inventory for docs/consolidation-plan.md.
set -eu
cd -- "${1:-$(dirname -- "$0")/..}/core/src"

count() { wc -l | tr -d ' '; }
lines() {
  for path in "$@"; do
    if [[ -f $path ]]; then
      printf '%s %s\n' "$path" "$(count < "$path")"
    else
      printf '%s 0\n' "$path"
    fi
  done
}
metric() {
  local label=$1
  shift
  printf '%s %s\n' "$label" "$("$@" | count)"
}
rust() { rg -n -H --no-heading -g '*.rs' "$@" 2>/dev/null || [[ $? -le 2 ]]; }
non_test() { awk '!/(_tests\.rs|\/tests\.rs|\/tests\/|test_support)[^:]*:/'; }
expression() { rust "$@" | non_test; }
collections() {
  sed -n "/^struct $1/,/^}/p" "$2" | awk '/HashMap|BTreeMap|HashSet|BTreeSet/ || ($0 ~ /Option<Vec/ && view)' view="$3"
}
accesses() {
  local pattern=$1
  shift
  expression -UPo "$pattern" "$@"
}

legacy=(sql.rs sql/branches.rs sql/facts.rs sql/flat.rs)
mapfile -t sql_modules < <(rg --files sql -g '*.rs' | sort | awk '!/(_tests\.rs|\/tests\.rs|\/tests\/)/')
sql=(sql.rs "${sql_modules[@]}")
lines "${legacy[@]}" sql/relation.rs sql/scalar.rs
metric sql_text expression 'sql!\(|format!\(' "${sql[@]}"
metric sql_text_legacy expression 'sql!\(|format!\(' "${legacy[@]}" sql/relation.rs
metric sql_macro_outside_printer rust 'sql!\(' "${legacy[@]}"
# SQL tokens are emitted by the relational printer and its scalar printer.
outside_printer() {
  expression "$@" "${sql[@]}" |
    awk '!/^sql\/relation\/printer\.rs:/'
}
metric sql_writers_outside_printer outside_printer 'sql!\(|Sql::concat\(|\bwrite(ln)?!\(|\.write_str\('
metric scalar_raw_fragments expression 'Expression::(Syntax|Sequence)\b|^    (Syntax|Sequence)\(' "${sql[@]}"
metric literal_syntax rust 'literal_syntax\(\)' sql.rs sql
metric legacy_branch_paths expression -o 'pushed_filter|branch_local|branch_row_stage|branch_value[a-z_]*' sql.rs sql
for name in disjoint_union disjoint_filters literal_disjunction branch_literals unique_facts physical_population compile_plan nominal_plans filter_time_read filter_table_read 'self.required('; do
  metric "$name" expression -F "$name" .
done

build=(module_graph.rs module_graph recoverability.rs invertibility.rs metric_properties.rs lua_boundary.rs lib.rs operations.rs model.rs)
compile=(read_model.rs read_model dimension_display.rs sql.rs sql explorer)
for accessor in cell_formula cell_result cell_result_required formula result require_result require_cell cell read cell_get_name cell_selector_bindings published_bindings physical_binding failed_recoveries cell_dimension_domain cell_display_value; do
  # Match the graph receivers for names also used by layout, binding and SQL builders.
  case $accessor in
    formula|result)
      pattern="\\b(store|physical)\\s*\\.\\K${accessor}(?=\\()"
      internal="\\b(store|self|physical)\\s*\\.\\K${accessor}(?=\\()"
      ;;
    cell|read)
      pattern="\\b(store|fetch|read_fetch|source_fetch|reader|cells|CURRENT_CELLS)\\s*\\.\\K${accessor}(?=\\()"
      internal=$pattern
      if [[ $accessor == cell ]]; then
        internal="\\b(store|self|fetch|reader|cells)\\s*\\.\\Kcell(?=\\()"
      fi
      ;;
    *)
      pattern="[.:]\\K${accessor}(?=\\()"
      internal=$pattern
      ;;
  esac
  printf '%s build=%s compile=%s storage_internal=%s shared_eval=%s\n' "$accessor" \
    "$(accesses "$pattern" "${build[@]}" | count)" \
    "$(accesses "$pattern" "${compile[@]}" | count)" \
    "$(accesses "$internal" storage.rs storage | count)" \
    "$(accesses "$pattern" semantic_plan/evaluation semantic_plan/*.rs | awk '!/semantic_plan\/presentation\./' | count)"
done
store_accessors() {
  sed -nE 's/^    pub\(crate\) fn (cell_formula|cell_result|cell_result_required|formula|result|require_result|require_cell|cell)\(.*/\1/p' storage/cells.rs
}
reader_accessors() {
  sed -n '/^pub(crate) trait ReadCells /,/^}/p' storage/cells.rs |
    sed -nE 's/^    fn (cell|read)\(.*/\1/p'
}
accessor_declarations() { store_accessors; reader_accessors; }
accessor_names() { accessor_declarations | sort -u; }
metric store_cell_accessors store_accessors
metric reader_cell_accessors reader_accessors
metric graph_accessor_names accessor_names
metric graph_accessor_declarations accessor_declarations
printf 'cell_disk_read_paths build=%s compile=%s\n' \
  "$(accesses '[.:]\K(cell_formula|cell_result|cell_result_required)(?=\()' "${build[@]}" | count)" \
  "$(accesses '[.:]\K(cell_formula|cell_result|cell_result_required)(?=\()' "${compile[@]}" | count)"
cell_decoders() {
  sed -nE "/^    (pub\\([^)]*\\) )?fn ($1)\\(/,/^    }/p" storage/cells.rs |
    rg 'codec::read_(formula|result)\(' || [[ $? -eq 1 ]]
}
metric cell_accessor_disk_decode_sites cell_decoders 'cell_formula|cell_result'
metric cell_load_disk_decode_sites cell_decoders load_cells
printf 'fetch_closures %s\n' "$(rg --no-heading -n -B5 -g '*.rs' 'cell_result_required\(' . | non_test | awk '/cell_formula\(/' | count)"
metric view_memo collections 'View<' dimension_display.rs 1
metric compiler_memo collections 'Compiler {' sql.rs 0
metric renderer_memo collections 'Renderer {' sql.rs 0
metric physical_type_sites rust 'KeyShape|fn physical_uncached|fn known_variant_tag|fn kind_name' sql.rs sql
metric names_with_type expression 'from_projection|cast_refined_|selected_key_|tuple_left_|tuple_right_|tuple_element_|display_text_' .
cast_spellings='"CAST\(|CAST\(NULL|TO_DOUBLE\(|TO_DECFLOAT\(|TO_NUMBER\('
metric raw_casts outside_printer "$cast_spellings"
metric cast_spellings_sql_modules expression "$cast_spellings" "${sql[@]}"
metric raw_casts_legacy expression "$cast_spellings" "${legacy[@]}"
metric raw_try_casts expression 'TRY_CAST\(' "${sql[@]}"
outside_scalar() { expression -o "$@" "${sql[@]}" | awk '!/^sql\/scalar\.rs:/'; }
metric cast_policy_variants outside_scalar 'CastPolicy::[[:alnum:]_]+'
metric cast_policy_bypass outside_scalar '(CastPolicy|Conversion)::[[:alnum:]_]+'
cast_modes_outside_owner() {
  outside_scalar 'CastMode::[[:alnum:]_]+' | awk '!/^sql\/relation\/printer\.rs:/'
}
metric cast_modes_outside_owner cast_modes_outside_owner
metric value_kind rust 'value_kind' .
# Count former row-label literals and their owners, excluding module paths.
# The historic expression also counted product:: calls and two cache keys.
metric data_tags expression 'product:[^:]|tuple_role_tag|fact_domain_label|FACT_TAG|read:\{' .
metric type_checks_legacy_spellings rust 'TYPEOF\(' sql.rs sql
metric type_checks_typed_constructors expression 'Sql::call\(Call::Typeof' sql.rs sql
metric type_checks expression 'TYPEOF\(|Sql::call\(Call::Typeof' sql.rs sql
metric disjoint_functions rust 'fn contradictory|fn disjoint_filters|fn literal_disjunction|fn compute_disjoint_union|^fn disjoint' semantic_plan/domains.rs sql recoverability.rs
metric field_projections rust 'fn project_field|fn projection_paths|fn project_role' .
lines semantic_plan/inference.rs semantic_plan/evaluation/inference.rs
metric relation_validators rust 'fn validate' sql/relation.rs
metric sql_error_sites rust 'Err\(|ok_or\(|ok_or_else|CoreError::(Internal|Semantic|Model)' dimension_display.rs "${sql[@]}"
metric display_type_errors rust DISPLAY_TYPE_ERROR sql/planner/display.rs
# Gate 6a. Every SQL generator module without tests, printer included.
generation_lines() { cat "${sql[@]}" | count; }
printf 'generation_code_lines %s\n' "$(generation_lines)"
printf 'binding_layer_lines %s\n' "$(cat dimension_display.rs sql/planner/reads.rs | count)"
# Lines of the matched expression with the enclosing function, outside the
# functions named in $2 (an ERE of names) and outside the printer.
in_functions() {
  local pattern=$1 excluded=${2:-^$}
  expression "$pattern" "${sql[@]}" | awk '!/^sql\/relation\/printer\.rs:/' |
    while IFS=: read -r file line text; do
      owner=$(awk -v n="$line" 'NR <= n && match($0, /fn [A-Za-z_0-9]+/) { f = substr($0, RSTART + 3, RLENGTH - 3) } NR == n { print f; exit }' "$file")
      [[ $owner =~ $excluded ]] || printf '%s:%s:%s:%s\n' "$file" "$line" "$owner" "$text"
    done
}
owners() { awk -F: '{ print $1 ":" $3 }' | sort -u; }
# Equality of two operands: `=`, null-safe equality and join keys. The owners
# are the functions that decide null safety.
equality='Operator::Equal\s*[,)]|^\s*Operator::Equal\s*$|Binary::NullSafe\s*[,)]|[^A-Za-z]JoinKey \{'
equality_sites() { in_functions "$equality" | awk '!/struct JoinKey|== Operator::Equal|operator ==/'; }
metric equality_builders equality_sites
metric equality_builder_owners eval 'equality_sites | owners'
# A static kind printed as text and compared as data.
metric type_checks_text expression 'ValueOp::TypeName|variant_tag\(|TYPEOF\(|Call::Typeof|Sql::text\("(INTEGER|VARCHAR|DOUBLE|DECIMAL|BOOLEAN|DATE|TIMESTAMP_TZ|TIME|VARIANT|OBJECT|ARRAY)"\)' "${sql[@]}"
# Casts built without consulting the conversion table in `convert`.
cast_builders='cast_scalar|cast_function|checked_function|product_cast|named_physical_conversion'
casts_outside_table() {
  in_functions "\\b($cast_builders)\\(|Cast::new\\(|CastMode::LegacyYearNumber" "^(convert|$cast_builders|nullable|may_raise)\$" |
    awk -v defs="fn ($cast_builders)[(]" '$0 !~ defs'
}
metric casts_outside_table casts_outside_table
# A cast mode or policy chosen outside `convert` while the policy type is
# closed to the callers.
cast_mode_choices() {
  in_functions 'CastPolicy::[A-Z]|CastMode::[A-Z]' '^(convert|nullable|may_raise)$' |
    awk '!/matches!\(|== CastMode|enum Cast(Mode|Policy)/'
}
metric cast_mode_choices cast_mode_choices

# SQL refusals are separate from wrapping sites in sql_error_sites. A source
# count is not evidence that check rejects every model that cannot be lowered.
metric unsupported_sql_classes expression '\bunsupported\(' sql/planner
metric legacy_year_modes expression 'LegacyYearNumber' sql
metric returned_view_preparation_owners expression 'fn check_returned\(' dimension_display.rs
metric displayability_preflights expression 'fn displayable\(' sql/planner
metric json_scalar_encoders expression 'fn json_scalar\(' sql/scalar.rs
# Runtime acceptance is evidence, not a count of error constructors. Supply the
# complete probe records; keep request errors (files without a returned view)
# separate from successful-check/model-SQL failures.
if [[ -n ${TYPEQL_PHASE_AUDIT:-} ]]; then
  node - "$TYPEQL_PHASE_AUDIT" <<'JS'
const fs = require('fs');
const rows = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const afterCheck = rows.filter(r => r.check_rc === 0 && r.sql_rc !== 0);
const request = afterCheck.filter(r => /saved file has no returned dimension/.test(r.error || r.sql_err || ''));
console.log('model_only_query_refusals', afterCheck.length - request.length);
console.log('request_only_query_refusals', request.length);
console.log('phase_boundary_models', rows.length);
JS
fi
