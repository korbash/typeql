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
return rows
