local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {buyer = tq.String, amt = tq.Integer}, {
  {ID = 1, BUYER = "ann", AMT = 10},
})
local none = D:filter(d.amt:gt(1000))
local obs = none:with_namespace(s)
local key = tq.tuple{level = "", buyer = tq.unit}
local rows = key:image()
rows.t = obs.amt:sum():at(tq.unit)
rows.n = none:count():at(tq.unit)
local key2 = tq.tuple{level = "buyer", buyer = obs.buyer}
local rows2 = key2:image()
rows2.t = obs.amt:sum{by = key2}
rows2.n = none:count{by = key2}
local all = tq.one_of{rows, rows2}
O:with_fields_in(O).All = all
local out = O.All:with_namespace(O)
out.lvl = out:case{{out:is(rows), rows.level}, {out:is(rows2), rows2.level}}
return out
