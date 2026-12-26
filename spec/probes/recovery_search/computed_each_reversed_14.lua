-- 14 stored subsets of Event whose tables lack v, one column each: the
-- only plan computes every set. Columns in the reverse order of the sets.
local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.Root = tq.dimension{key = tq.Integer}
local R = n.Root:with_namespace(n)
local roots = n.Root:materialized_as{database = "fixture", table = "RS_ROOT"}
roots.ID = R.id.key[1]
w.ROOT = roots
n.Event = tq.dimension{key = tq.Integer}
local E = n.Event:with_namespace(n)
E:declare("root", n.Root)
E:declare("v", tq.Integer)
local events = n.Event:materialized_as{database = "fixture", table = "RS_EVENT"}
events.ID = E.id.key[1]
events.ROOT = E.root.id.key[1]
events.V = E.v
local N = 14
for i = 1, N do
  E:declare("f" .. i, tq.Bool)
  events["F" .. i] = E["f" .. i]
end
w.EVENT = events
local sums = {}
for i = 1, N do
  local name = "E" .. i
  n[name] = n.Event:filter(E["f" .. i])
  local part = n[name]:materialized_as{database = "fixture", table = "RS_EVENT_" .. i}
  part.ID = E.id.key[1]
  part.ROOT = E.root.id.key[1]
  w["T" .. i] = part
  local set = n[name]:with_namespace(n)
  sums[i] = set.v:sum{by = set.root}
end
local o = n.Root:with_namespace(O)
o.identifier = R.id.key[1]
for i = N, 1, -1 do
  o[("x%02d"):format(N + 1 - i)] = sums[i]
end
return o
