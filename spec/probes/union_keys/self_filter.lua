local s = tq.use("union_self")
local D = s.Deal
local O = tq.file_namespace("output")
-- Deals selected by a field of the deal they name.
O.Under = D:filter(D.party.deal_amount:gt(15))
local out = O.Under:with_namespace(O)
out.n = D.id.key[1]
out.over = D.party.deal_amount
return out
