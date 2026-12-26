local s = tq.use("latest_branches")
local o = tq.namespace("profiles")
local O = tq.file_namespace("output")
tq.use(o)
tq.set_default_namespace(o)
local A = s.Account
local K = A
-- The tests are published flags of the account. A selection by a flag keeps
-- the facts its test keeps, so the two published sets stay disjoint and one
-- namespace holds the same names on both.
A.is_old = K.latest:is(s.Old)
A.is_new = K.latest:is(s.New)
o.Early = A:filter(A.is_old):filter(K.latest.stamp:lt(5):coalesce(false))
o.Late = A:filter(A.is_new)
o.Early.platform = "legacy"
o.Early.label = K.latest.label
o.Late.platform = "modern"
o.Late.label = K.latest.label
o.Late.site = K.latest.platform:lower()
o.Profile = tq.one_of{o.Early, o.Late}
local out = o.Profile:with_namespace(O)
out.code = o.Profile.id.key[1]
out.platform = o.Profile.platform
out.label = o.Profile.label
out.site = o.Profile.site
out.old = o.Profile.is_old
return out
