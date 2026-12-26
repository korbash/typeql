
local n = tq.namespace("ck")
tq.use(n)
tq.set_default_namespace(n)
n.Root = tq.dimension{key = tq.Integer}
local Root = n.Root

Root:declare("tag", tq.String, {inverse = true})
n.Fixed = Root:filter(Root.tag:eq("fixed"))
local rows = n.Fixed:materialized_as{database = "fixture", table = "T_INT", key = {"ID"}}
rows.ID = Root.id.key[1]
n.ITEM = rows
n.Fixed:require_storage{from = {n.ITEM}}
n.Probe = tq.dimension{key = tq.Integer}
local Probe = n.Probe

local input = tq.catalog{schema = Probe, rows = {{ID = 1}}}
input.ID = Probe.id.key[1]
n.INPUT = input
Probe:require_storage{from = {n.INPUT}}
local out = Probe:with_namespace(tq.file_namespace("out"))
out.ok = Probe.id.key[1]
out.value = n.Fixed.tag:inverse(Probe.id.key[1]:literal("fixed", tq.String)).id.key[1]
return out
