local s = tq.use("union_promise")
local Deal = s.Deal
-- Groups by a fact of either selection: user 1 of both is one group.
local I = Deal.either:image{"user"}
I.deals = Deal:count{by = Deal.either}
I.user_tax = I.user.tax
I.user_bonus = I.user.bonus
return I
