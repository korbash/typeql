local s = tq.use("union_keys")
local Audit = s.Audit
-- A reference to a state of either history. Audits 5 and 8 name the same
-- state of the stock and audit 4 the state of the part with the equal key.
local out = Audit:with_namespace(tq.file_namespace("output"))
out.n = Audit.id.key[1]
out.seen = Audit.seen
out.price = Audit.seen.price
out.same = Audit:count{by = Audit.seen}:at(Audit.seen)
return out
