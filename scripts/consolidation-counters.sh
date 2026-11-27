#!/usr/bin/env bash
# Source inventory for docs/consolidation-plan.md.
set -eu
cd -- "$(dirname -- "$0")/../core/src"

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
non_test() { awk '!/(_tests\.rs|\/tests\.rs|\/tests\/|test_support)/'; }
expression() { rust "$@" | non_test; }
collections() {
  sed -n "/^struct $1/,/^}/p" "$2" | awk '/HashMap|BTreeMap|HashSet|BTreeSet/ || ($0 ~ /Option<Vec/ && view)' view="$3"
}
accesses() {
  local accessor=$1
  shift
  expression "[.:]${accessor}\\(" "$@"
}

sql=(sql.rs sql/branches.rs sql/facts.rs sql/flat.rs sql/relation.rs sql/scalar.rs)
legacy=(sql.rs sql/branches.rs sql/facts.rs sql/flat.rs)
lines "${sql[@]}"
metric sql_text rust 'sql!\(|format!\(' "${legacy[@]}" sql/relation.rs
metric sql_text_with_scalar rust 'sql!\(|format!\(' "${sql[@]}"
metric sql_macro_outside_printer rust 'sql!\(' "${legacy[@]}"
metric literal_syntax rust 'literal_syntax\(\)' sql.rs sql
metric legacy_branch_paths expression -o 'pushed_filter|branch_local|branch_row_stage|branch_value[a-z_]*' sql.rs sql
for name in disjoint_union disjoint_filters literal_disjunction branch_literals unique_facts physical_population compile_plan nominal_plans filter_time_read filter_table_read 'self.required('; do
  metric "$name" expression -F "$name" .
done

build=(module_graph.rs module_graph recoverability.rs invertibility.rs metric_properties.rs lua_boundary.rs lib.rs operations.rs model.rs)
compile=(read_model.rs read_model dimension_display.rs semantic_plan/presentation.rs semantic_plan/presentation sql.rs sql explorer)
for accessor in cell_formula cell_result cell_result_required cell_get_name cell_selector_bindings published_bindings physical_binding failed_recoveries cell_dimension_domain cell_display_value; do
  printf '%s build=%s compile=%s storage_internal=%s shared_eval=%s\n' "$accessor" \
    "$(accesses "$accessor" "${build[@]}" | count)" \
    "$(accesses "$accessor" "${compile[@]}" | count)" \
    "$(accesses "$accessor" storage.rs storage | count)" \
    "$(accesses "$accessor" semantic_plan/evaluation semantic_plan/*.rs | awk '!/semantic_plan\/presentation\./' | count)"
done
printf 'fetch_closures %s\n' "$(rg --no-heading -n -B5 -g '*.rs' 'cell_result_required\(' . | non_test | awk '/cell_formula\(/' | count)"
metric view_memo collections 'View<' semantic_plan/presentation.rs 1
metric compiler_memo collections 'Compiler {' sql.rs 0
metric renderer_memo collections 'Renderer {' sql.rs 0
metric physical_type_sites rust 'KeyShape|fn physical_uncached|fn known_variant_tag|fn kind_name' sql.rs sql
metric names_with_type expression 'from_projection|cast_refined_|selected_key_|tuple_left_|tuple_right_|tuple_element_|display_text_' .
metric raw_casts rust '"CAST\(|CAST\(NULL|TO_DOUBLE\(|TO_DECFLOAT\(|TO_NUMBER\(' "${legacy[@]}"
printf 'cast_policy_bypass %s\n' "$(rust 'CastPolicy::(Proven|Discriminated|Nullable)' sql.rs sql | awk '!/scalar\.rs:/' | count)"
metric value_kind rust 'value_kind' .
metric data_tags expression 'product:|tuple_role_tag|fact_domain_label|FACT_TAG|read:\{' .
metric type_checks rust 'TYPEOF\(' sql.rs sql
metric disjoint_functions rust 'fn contradictory|fn disjoint_filters|fn literal_disjunction|fn compute_disjoint_union|^fn disjoint' semantic_plan/domains.rs sql recoverability.rs
metric field_projections rust 'fn project_field|fn projection_paths|fn project_role' .
lines semantic_plan/inference.rs semantic_plan/evaluation/inference.rs
metric relation_validators rust 'fn validate' sql/relation.rs
metric sql_error_sites rust 'Err\(|ok_or\(|ok_or_else|CoreError::(Internal|Semantic|Model)' dimension_display.rs semantic_plan/presentation.rs semantic_plan/presentation/*.rs "${sql[@]}"
metric display_type_errors rust DISPLAY_TYPE_ERROR semantic_plan/presentation/display.rs
