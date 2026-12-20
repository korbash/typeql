local support = tq.use("probe_support")
local support = support.build
local M = tq.namespace("probe_round16_work")

function M.terms(n, fields, storage)
    local base = support(fields, storage)
    local rows, row = base("rows", tq.Integer, {live = tq.Bool}, {
        {ID = 1, LIVE = true}, {ID = 2, LIVE = false},
    })
    local value = row.id.key[1]
    for _ = 1, n do
        value = rows:case{{row.live, value + 1}, default = value}
    end
    local output = rows:filter(value:eq(n + 1))
    output.identifier = row.id.key[1]
    output.value = value
    return output
end


