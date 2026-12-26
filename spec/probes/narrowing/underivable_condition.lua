-- A subset whose filter also reads a property the table does not store: no
-- row condition follows from it, so every row of the table is a fact of the
-- subset (semantics §5.4.1, rule 7) and has the types the subset gives.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Q = tq.dimension{key = tq.Integer}
local q = s.Q:with_namespace(s)
q:declare("closed", tq.Integer | nil)
q:declare("flag", tq.Bool | nil)
s.Kept = s.Q:filter(q.closed:is_not():and_(q.flag))
local kept = s.Kept:with_namespace(s)
local t = s.Kept:materialized_as{database = "fixture", table = "NR_KEPT", key = {"ID"}}
t.ID = q.id.key[1]
t.CLOSED = q.closed
dwh.NR_KEPT = t
kept:require_storage{from = {dwh.NR_KEPT}}
local out = s.Kept:with_namespace(O)
out.identifier = q.id.key[1]
out.closed = kept.closed
out.closed_or = kept.closed:coalesce(-1)
return out
