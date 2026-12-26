
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
local report = tq.use("probe_cube").build
local function roles(input) return {kk = input.ok:is_not():choose(tq.value(tq.Day, "2026-01-01"), tq.value(tq.Day, "2026-01-02"))} end
local cube = report(P, s, roles, {"kk"}, {{}, {"kk"}}, {cnt = function(input, key) return input:count{by = key} end, sm = function(input, key) return input.v:sum{by = key} end})
return cube
