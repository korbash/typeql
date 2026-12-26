local s = tq.use("latest_branches")
local A = s.Account
local K = A
-- Early accounts end on the old version, late ones on the new version. The
-- latest state is one value, so no account is in both sets, and neither is
-- an account of a further selection of the early ones. The same name on
-- both is one function of their union.
local Old = A:filter(K.latest:is(s.Old))
local Early = Old:filter(K.latest.stamp:lt(5):coalesce(false))
local Late = A:filter(K.latest:is(s.New))
Early.code = Early.id.key[1]
Early.platform = "legacy"
Early.label = K.latest.label
Early.since = K.latest.stamp
Late.code = Late.id.key[1]
Late.platform = "modern"
Late.label = K.latest.label
Late.site = K.latest.platform:lower()
return tq.one_of{Early, Late}
