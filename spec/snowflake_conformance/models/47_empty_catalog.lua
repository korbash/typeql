
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {g = tq.String, v = tq.Number}, {})
local out = tq.Unit:with_namespace(O)
out.n = D:count()
out.s = d.v:sum()
out.u = d.g:uniq()
out.mx = d.g:max()
return out
