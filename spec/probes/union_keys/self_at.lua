local s = tq.use("union_self")
local D = s.Deal
local O = tq.file_namespace("output")
-- Every party of the union with the deals that name it.
local P = s.Party
local out = P:with_namespace(O)
out.is_deal = P:is(s.AnyDeal)
out.number = P:case{{P:is(s.AnyDeal), s.AnyDeal.id.key[1]}, {P:is(s.User), s.User.id.key[1]}}
out.deals = D:count{by = D.party}:at(P)
out.own_amount = P.deal_amount
return out
