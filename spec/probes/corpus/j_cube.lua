
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local report = tq.use("probe_cube").build
local function roles(input) return {k = tq.tuple(input.day, input.isu), d = input.amt} end
local cube = report(Deal, s, roles, {"k", "d"}, {{}, {"k"}}, {cnt = function(input, key) return input:count{by = key} end})
return cube
