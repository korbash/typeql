
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local report = tq.use("probe_cube").build
local function roles(input) return {k = input.k} end
local cube = report(G:filter(g.ok), s, roles, {"k"}, {{}, {"k"}}, {s = function(input, key) return (input.big * 2):sum{by = key} end})
return cube
