
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local out = Deal:with_namespace(O)
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
for i = 1, 129 do
  local d = (i % 2 == 1) and user or bot
  out[string.format("c%03d", i)] = d.id.key[1]:inverse(deal.aid + i):with_namespace(s).name
end
return out
