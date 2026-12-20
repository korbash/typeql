

local n = tq.namespace("constant_key")
tq.use(n)
tq.set_default_namespace(n)
n.Root = tq.dimension{key = tq.Integer}
local Root = n.Root

Root:declare("tag", tq.String, {inverse = true})
n.Fixed = Root:filter(Root.tag:eq("fixed"))
local Fixed = n.Fixed
local rows = Fixed:materialized_as{database = "fixture", table = "ITEM", key = {"ID"}}
rows.ID = Root.id.key[1]
n.ITEM = rows
Fixed:require_storage{from = {n.ITEM}}
n.Probe = tq.dimension{key = tq.Integer}
local Probe = n.Probe

local input = tq.catalog{schema = Probe, rows = {{ID = 1}}}
input.ID = Probe.id.key[1]
n.INPUT = input
Probe:require_storage{from = {n.INPUT}}
local out = Probe:with_namespace(tq.file_namespace("out"))
out.value = Fixed.tag:inverse(Probe.id.key[1]:literal("fixed", tq.String)).id.key[1]
return out
