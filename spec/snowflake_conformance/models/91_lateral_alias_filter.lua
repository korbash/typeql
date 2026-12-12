-- A normalized code is read by the filter and by two outputs.
local ns = tq.file_namespace("model")
ns.Item = tq.dimension()
local item = ns.Item:with_namespace(ns)
item:declare("id", tq.Integer, {inverse = true})
item:declare("code", tq.String | nil)
local t = tq.catalog{schema = ns.Item, rows = {
  {ID = 1, CODE = " abc "}, {ID = 2, CODE = "  "}, {ID = 3}, {ID = 4, CODE = "xy"},
}}
t.ID = item.id
t.CODE = item.code
ns.ITEMS = t
item:require_storage{from = {ns.ITEMS}}
local norm = item.code:strip():upper()
local nonempty = ns.Item:case{{norm:ne(""), norm}}
local output = tq.file_namespace("output")
output.Rows = ns.Item:filter(nonempty:is_not())
local out = output.Rows:with_namespace(output)
out.id = item.id
out.norm = norm
out.is_abc = norm:eq("ABC")
return out
