require("other")
local tq = require("typeql")
local n = tq.namespace("constant_key")
tq.use(n)
tq.set_default_namespace(n)
n.Root = tq.dimension()
local Root = n.Root
Root:declare("id", tq.Integer, {inverse = true})
Root:declare("tag", tq.String, {inverse = true})
n.Fixed = Root:filter(Root.tag:eq("fixed"))
local Fixed = n.Fixed
local rows = Fixed:materialized_as{database = "fixture", table = "ITEM", key = {"ID"}}
rows.ID = Root.id
n.ITEM = rows
Fixed:from{n.ITEM}
n.Probe = tq.dimension()
local Probe = n.Probe
Probe:declare("id", tq.Integer, {inverse = true})
local input = tq.catalog{schema = Probe, rows = {{ID = 1}}}
input.ID = Probe.id
n.INPUT = input
Probe:from{n.INPUT}
local out = Probe:with_namespace(tq.file_namespace("out"))
out.value = Fixed.tag:inverse(Probe.id:literal("fixed", tq.String)).id
return out
