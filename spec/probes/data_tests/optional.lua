-- Check B on present rows of the optional table. The full binding uses
-- zero for a missing row and for a stored NULL.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)
Deal.identifier = Deal.id.key[1]
Deal:declare("bonus", tq.Number)
local d = n.Deal:materialized_as{database = "fixture", table = "RV_O_DEALS"}
d.ID = Deal.id.key[1]
w.DEALS = d
local o = n.Deal:materialized_as{database = "fixture", table = "RV_O_BONUS", optional = true}
local row = o:row{B = tq.Number}
o.ID = Deal.id.key[1]
o[row.B:coalesce(0)] = Deal.bonus
w.BONUS = o
Deal:require_storage{from = {w.DEALS, w.BONUS}}
return n.Deal
