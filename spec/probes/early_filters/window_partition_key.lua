-- Defect 4: a filter on the partition key commutes with the window.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Deal, d = base("Deal", tq.Integer, {g = tq.Integer, at = tq.Integer}, {
  {ID = 1, G = 1, AT = 10}, {ID = 2, G = 1, AT = 20},
  {ID = 3, G = 2, AT = 15}, {ID = 4, G = 2, AT = 25},
  {ID = 5, G = 3, AT = 5}, {ID = 6, G = 1, AT = 30}})
d.rank = d.at:row_number{partition_by = d.g, order_by = d.at}
O.Rows = Deal:filter(d.g:eq(1):and_(d.at:gt(10)))
local out = O.Rows:with_namespace(O)
out.identifier = d.id.key[1]
out.rank = d.rank
return out
