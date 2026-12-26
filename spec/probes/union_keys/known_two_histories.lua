local s = tq.use("union_known")
local E = s.Event
-- Known keys of two histories: the key is a text in one and a number in the other.
local out = E:with_namespace(tq.file_namespace("output"))
out.n = E.id.key[1]
out.key = E.subject.id.key[1]
out.subject = E.subject.id
return out
