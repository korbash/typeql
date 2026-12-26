-- N derived sets, each stored in its own table and computable from the
-- table of the whole set: N choices of two alternatives. The column `bad`
-- reads a property no table stores, whatever these choices are.
local N = 16
local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.Root = tq.dimension{key = tq.Integer}
local R = n.Root:with_namespace(n)
R:declare("missing", tq.Integer)
local roots = n.Root:materialized_as{database = "fixture", table = "RS_ROOT"}
roots.ID = R.id.key[1]
w.ROOT = roots
n.Event = tq.dimension{key = tq.Integer}
local E = n.Event:with_namespace(n)
E:declare("root", n.Root)
local events = n.Event:materialized_as{database = "fixture", table = "RS_EVENT"}
events.ID = E.id.key[1]
events.ROOT = E.root.id.key[1]
for i = 1, N do
  E:declare("f" .. i, tq.Bool)
  events["F" .. i] = E["f" .. i]
end
w.EVENT = events
local o = n.Root:with_namespace(O)
for i = 1, N do
  local name = "E" .. i
  n[name] = n.Event:filter(E["f" .. i])
  local part = n[name]:materialized_as{database = "fixture", table = "RS_EVENT_" .. i}
  part.ID = E.id.key[1]
  part.ROOT = E.root.id.key[1]
  w["T" .. i] = part
  o["c" .. i] = n[name]:count{by = n[name]:with_namespace(n).root}
end
o.bad = R.missing
return o
