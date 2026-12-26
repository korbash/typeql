local s = tq.use("latest_branches")
local A = s.Account
local K = A
-- On a late account the latest state is of the new version, whose platform
-- is required: the field has no Null.
local Late = A:filter(K.latest:is(s.New))
Late.code = Late.id.key[1]
Late.platform = K.latest.platform
return Late
