local s = tq.use("union_known")
local K = s.UserKey
-- The key of a known user is its text, with or without a live profile.
local out = K:with_namespace(tq.file_namespace("output"))
out.code = K.id.key[1]
out.name = K.latest.name
return out
