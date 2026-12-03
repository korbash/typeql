local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
s.NoStore = tq.dimension()
local ns = s.NoStore:with_namespace(s)
ns:declare("id", tq.Integer, {inverse = true})
ns:declare("v", tq.Integer)
local report = require("cube")
local function roles(input) return {v = input.v} end
local cube = report(s.NoStore, s, roles, {"v"}, {{}, {"v"}}, {cnt = function(input, key) return input:count{by = key} end})
return cube
