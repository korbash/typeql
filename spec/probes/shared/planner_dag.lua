local support = tq.use("probe_support")

local M = tq.namespace("probe_planner_dag")

function M.guarded_lookups(n, storage, fields)
    local base = support.build(fields, storage)
    local data = {}
    for id = 1, 16 do data[id] = {ID = id, LIVE = id < 16} end
    local rows, row = base("rows", tq.Integer, {live = tq.Bool}, data)
    local value = row.id.key[1]
    for _ = 1, n do
        local next_id = row.id.key[1]:inverse(value + 1):with_namespace(fields).id.key[1]
        value = rows:case{{row.live:and_(value:is_not()), next_id}, default = value}
    end
    local out = rows:with_namespace(tq.file_namespace("output"))
    out.identifier = row.id.key[1]
    out.value = value
    return out
end

function M.recovery_terms(n, storage, fields)
    fields.Rows = tq.dimension{key = tq.Integer}
    local rows = fields.Rows
    local row = rows:with_namespace(fields)

    row:declare("live", tq.Bool)
    local out = rows:with_namespace(tq.file_namespace("output"))
    local value = row.id.key[1]
    for _ = 1, n do
        value = rows:case{{row.live, value + 1}, default = value}
    end
    out.identifier = row.id.key[1]
    out.value = value
    local table = tq.catalog{schema = rows, rows = {
        {ID = 1, LIVE = true, FORMULA = 1 + n, ALIAS = 1 + n},
        {ID = 2, LIVE = false, FORMULA = 2, ALIAS = 2},
    }}
    table.ID = row.id.key[1]
    table.LIVE = row.live
    table.FORMULA = value
    table.ALIAS = out.value
    storage.ROWS = table
    row:require_storage{from = {storage.ROWS}}
    return out
end

function M.branch_populations(n, storage, fields)
    local base = support.build(fields, storage)
    local rows, row = base("rows", tq.Integer, {live = tq.Bool}, {
        {ID = 1, LIVE = true}, {ID = 2, LIVE = false},
    })
    local value = row.id.key[1]:gt(0)
    for _ = 1, n do value = value:and_(value) end
    local subset = rows:filter(row.live:and_(value))
    local selected = rows:case{{row.live, rows:is(subset)}, default = false}
    local out = rows:with_namespace(tq.file_namespace("output"))
    out.identifier = row.id.key[1]
    out.selected = selected
    return out
end


