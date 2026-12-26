local s = tq.use("union_known")
local U = s.User
-- A selection of known keys keeps their key.
local out = U:with_namespace(tq.file_namespace("output"))
out.code = U.id.key[1]
out.name = U.latest.name
return out
