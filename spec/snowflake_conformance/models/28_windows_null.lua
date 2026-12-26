
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {g = tq.String | nil, v = tq.Integer | nil}, {
  {ID = 1, G = "a", V = 3}, {ID = 2, G = "a"}, {ID = 3, G = "a", V = 1},
  {ID = 4, V = 5}, {ID = 5, V = 6},
  {ID = 6, G = "b", V = 9007199254740993}, {ID = 7, G = "b", V = 9007199254740992}})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.rn = d.v:row_number{partition_by = d.g, order_by = d.v}
out.prev = d.v:lag{partition_by = d.g, order_by = d.v}
out.prev_all = d.id.key[1]:lag{order_by = d.v}
return out
