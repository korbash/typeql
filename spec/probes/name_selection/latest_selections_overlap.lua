local s = tq.use("latest_branches")
local o = tq.namespace("profiles")
tq.use(o)
tq.set_default_namespace(o)
local A = s.Account
local K = A
-- Tests of different values exclude nothing: an old account can have an
-- early stamp. Neither do tests of one value whose ranges meet.
o.Old = A:filter(K.latest:is(s.Old))
o.Early = A:filter(K.latest.stamp:lt(5))
o.Live = A:filter(K.latest:is(s.Old, s.New))
o.Old.platform = "legacy"
o.Early.platform = "early"
o.Live.label = "live"
o.Old.label = "old"
local out = o.Live:with_namespace(tq.file_namespace("output"))
out.code = o.Live.id.key[1]
return out
