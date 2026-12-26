-- Defect 4: a window read only for a filtered population numbers only the
-- partitions present in that population; the numbering stays the one over
-- all rows of each partition.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Deal, d = base("Deal", tq.Integer, {g = tq.Integer, at = tq.Integer, paid = tq.Bool}, {
  {ID = 1, G = 1, AT = 10, PAID = false}, {ID = 2, G = 1, AT = 20, PAID = true},
  {ID = 3, G = 2, AT = 15, PAID = false}, {ID = 4, G = 2, AT = 25, PAID = false},
  {ID = 5, G = 3, AT = 5, PAID = true}, {ID = 6, G = 1, AT = 30, PAID = true}})
d.rank = d.at:row_number{partition_by = d.g, order_by = d.at}
O.Rows = Deal:filter(d.paid)
local out = O.Rows:with_namespace(O)
out.identifier = d.id.key[1]
out.rank = d.rank
return out
