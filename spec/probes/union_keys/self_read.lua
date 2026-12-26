local s = tq.use("union_self")
local D = s.Deal
local O = tq.file_namespace("output")
-- A field of the deal found through the party, and a field of the user.
local out = D:with_namespace(O)
out.n = D.id.key[1]
out.is_deal = D.party:is(s.AnyDeal)
out.party_amount = D.party.deal_amount
out.party_name = D.party.name
out.parent_amount = D.parent.amount
return out
