local s = tq.use("union_self")
local D = s.Deal
local O = tq.file_namespace("output")
-- One group per party: the deal with number 1 and the user with number 1
-- are counted apart.
local I = D.party:image{"who"}
I.deals = D:count{by = D.party}
I.total = D.amount:sum{by = D.party}
return I
