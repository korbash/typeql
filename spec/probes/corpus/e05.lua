local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
-- keys differing only in null component; all-null tuple is a group
local key = tq.tuple(deal.tag, deal.isu)
local I = key:image{"tag", "isu"}
I.n = Deal:count{by = key}
return I
