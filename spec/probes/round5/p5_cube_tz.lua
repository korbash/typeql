
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local report = tq.use("probe_cube").build
local function roles(input) return {kk = input.ok:choose(tq.tuple(input.at:to_timezone(input.zone):to_day(), input.k), nil)} end
local cube = report(G, s, roles, {"kk"}, {{}, {"kk"}}, {cnt = function(input, key) return input:count{by = key} end})
return cube
