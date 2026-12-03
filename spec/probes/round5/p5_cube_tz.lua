local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local report = require("cube")
local function roles(input) return {kk = input.ok:choose(tq.tuple(input.at:to_timezone(input.zone):to_day(), input.k), nil)} end
local cube = report(G, s, roles, {"kk"}, {{}, {"kk"}}, {cnt = function(input, key) return input:count{by = key} end})
return cube
