local s = tq.use("union_self")
local D = s.Deal
local O = tq.file_namespace("output")
-- Two steps: the party of the party, and the parent of the parent.
local out = D:with_namespace(O)
out.n = D.id.key[1]
out.second_amount = D.party.next.deal_amount
out.second_name = D.party.next.name
out.grand_amount = D.parent.parent.amount
return out
