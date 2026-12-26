local s = tq.use("union_self")
local D = s.Deal
-- The party is a current deal or, when the parent is not one, the buyer.
local P = tq.one_of{s.Deal, s.User}
local own = P:case{{P:is(s.Deal), s.Deal.amount}}
local party = D.parent:is(s.Deal):choose(D.parent, D.buyer)
local out = D:with_namespace(tq.file_namespace("output"))
out.n = D.id.key[1]
out.own = own:at(party)
out.name = party.name
return out
