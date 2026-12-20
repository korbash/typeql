local support = tq.use("probe_support")
-- Nine rows covering three-valued b x c plus nullable integer x.
local s = tq.namespace("tv")
local dwh = tq.file_namespace("physical")
tq.use(s)
tq.set_default_namespace(s)
local base = support.build(s, dwh)
local T, F = true, false
local rows, row = base("Rows", tq.Integer, {b = tq.Bool | nil, c = tq.Bool | nil, x = tq.Integer | nil}, {
  {ID = 1, B = T, C = T, X = 1}, {ID = 2, B = T, C = F, X = 2}, {ID = 3, B = T},
  {ID = 4, B = F, C = T, X = 3}, {ID = 5, B = F, C = F}, {ID = 6, B = F, X = 4},
  {ID = 7, C = T, X = 5}, {ID = 8, C = F}, {ID = 9, X = 6}})
local out_ns = tq.file_namespace("output")
tq.namespace("probe_tv17").build = function()
  local out = rows:with_namespace(out_ns)
  out.identifier = row.id.key[1]
  return {s = s, rows = rows, row = row, out = out}
end
