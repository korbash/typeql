local s = tq.use("union_self")
local D = s.Deal
local O = tq.file_namespace("output")
-- Aggregates over the deal found through the party.
local out = tq.Unit:with_namespace(O)
out.parties = D.party:uniq()
out.found = D.party.deal_amount:count()
out.amount = D.party.deal_amount:sum()
out.users = D.party.name:count()
return out
