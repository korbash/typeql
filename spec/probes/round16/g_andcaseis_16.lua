local tq = require("typeql")
local fields = tq.namespace("dag_fields")
local storage = tq.file_namespace("physical")
tq.use(fields)
tq.set_default_namespace(fields)
local base = require("support")(fields, storage)
local rows, row = base("rows", tq.Integer, {live = tq.Bool}, {{ID = 1, LIVE = true}, {ID = 2, LIVE = false}})
local value = row.id:gt(0)
for _ = 1, 16 do value = value:and_(value) end
local out = rows:with_namespace(tq.file_namespace("output"))
out.id = row.id
local subset = rows:filter(row.live:and_(value))
out.selected = rows:case{{row.live, rows:is(subset)}, default = false}
return out
