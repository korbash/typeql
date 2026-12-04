
local fields = tq.namespace("dag_fields")
local storage = tq.file_namespace("physical")
tq.use(fields)
tq.set_default_namespace(fields)
return tq.use("probe_planner_dag").branch_populations(64, storage, fields)
