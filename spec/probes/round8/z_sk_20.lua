local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.id = g.id
out.v = G:case{{g.ok:and_(g.big:lt(300000)), (g.big * 2) + 0}, {g.ok:and_(g.big:lt(600000)), (g.big * 2) + 1}, {g.ok:and_(g.big:lt(900000)), (g.big * 2) + 2}, {g.ok:and_(g.big:lt(1200000)), (g.big * 2) + 3}, {g.ok:and_(g.big:lt(1500000)), (g.big * 2) + 4}, {g.ok:and_(g.big:lt(1800000)), (g.big * 2) + 5}, {g.ok:and_(g.big:lt(2100000)), (g.big * 2) + 6}, {g.ok:and_(g.big:lt(2400000)), (g.big * 2) + 7}, {g.ok:and_(g.big:lt(2700000)), (g.big * 2) + 8}, {g.ok:and_(g.big:lt(3000000)), (g.big * 2) + 9}, {g.ok:and_(g.big:lt(3300000)), (g.big * 2) + 10}, {g.ok:and_(g.big:lt(3600000)), (g.big * 2) + 11}, {g.ok:and_(g.big:lt(3900000)), (g.big * 2) + 12}, {g.ok:and_(g.big:lt(4200000)), (g.big * 2) + 13}, {g.ok:and_(g.big:lt(4500000)), (g.big * 2) + 14}, {g.ok:and_(g.big:lt(4800000)), (g.big * 2) + 15}, {g.ok:and_(g.big:lt(5100000)), (g.big * 2) + 16}, {g.ok:and_(g.big:lt(5400000)), (g.big * 2) + 17}, {g.ok:and_(g.big:lt(5700000)), (g.big * 2) + 18}, {g.ok:and_(g.big:lt(6000000)), (g.big * 2) + 19}, default = g.k}
return out
