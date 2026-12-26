local s = tq.use("latest_branches")
local o = tq.namespace("profiles")
local O = tq.file_namespace("output")
tq.use(o)
tq.set_default_namespace(o)
local A = s.Account
local K = A
A.is_old = K.latest:is(s.Old)
A.is_new = K.latest:is(s.New)
-- Local selections by published flags prepare their fields, and the union
-- is published with them in one step. A reader takes the fields from it.
local Early = A:filter(A.is_old)
local Late = A:filter(A.is_new)
Early.code = Early.id.key[1]
Early.platform = "legacy"
Early.since = K.latest.stamp
Late.code = Late.id.key[1]
Late.platform = "modern"
o:with_fields_in(o).Profile = tq.one_of{Early, Late}
o.Stamped = o.Profile:filter(o.Profile.since:gt(3):coalesce(o.Profile.platform:eq("modern")))
local Stamped = o.Stamped
local out = Stamped:with_namespace(O)
out.code = Stamped.code
out.platform = Stamped.platform
out.since = Stamped.since
return out
