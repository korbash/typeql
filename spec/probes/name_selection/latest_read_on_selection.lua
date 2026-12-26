local s = tq.use("latest_branches")
local A = s.Account
local K = A
-- The latest state read through the selection itself, not through the keys.
local Late = A:filter(K.latest:is(s.New))
Late.code = Late.id.key[1]
Late.site = Late.latest.platform:lower()
return Late
