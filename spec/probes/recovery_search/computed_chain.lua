-- S2 is a stored subset of the stored subset S1 of Event. Neither table
-- stores v; the table of Event does. Summing v over S2 needs both sets
-- computed: computing S2 alone reads the table of S1, which lacks v too.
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
E:declare("f", tq.Bool)
E:declare("g", tq.Bool)
events.F1 = E.f
events.G = E.g
w.EVENT = events
n.S1 = n.Event:filter(E.f)
local first = n.S1:materialized_as{database = "fixture", table = "RS_S1"}
first.ID = E.id.key[1]
first.ROOT = E.root.id.key[1]
first.G = E.g
w.S1 = first
n.S2 = n.S1:filter(E.g)
local second = n.S2:materialized_as{database = "fixture", table = "RS_S2"}
second.ID = E.id.key[1]
second.ROOT = E.root.id.key[1]
w.S2 = second
local S1 = n.S1:with_namespace(n)
local S2 = n.S2:with_namespace(n)
local o = n.Root:with_namespace(O)
o.identifier = R.id.key[1]
o.c1 = n.S1:count{by = S1.root}
o.c2 = n.S2:count{by = S2.root}
o.x = S2.v:sum{by = S2.root}
return o
