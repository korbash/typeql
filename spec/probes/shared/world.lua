local support = tq.use("probe_support")
tq.namespace("probe_world").build = function(s, dwh)
  local base = support.build(s, dwh)
  local W = {}
  W.User, W.user = base("User", tq.Integer, {name = tq.String, tier = tq.String | nil, score = tq.Integer | nil}, {
    {ID = 42, NAME = "u42", TIER = "gold", SCORE = 5},
    {ID = 7, NAME = "u7", TIER = "vip"},
    {ID = 1, NAME = "u1", SCORE = 3},
    {ID = 9, NAME = "u9", TIER = "gold", SCORE = 0}})
  W.Bot, W.bot = base("Bot", tq.Integer, {name = tq.String, power = tq.Integer | nil}, {
    {ID = 42, NAME = "b42", POWER = 2},
    {ID = 8, NAME = "b8"},
    {ID = 7, NAME = "b7", POWER = 0}})
  W.Svc, W.svc = base("Svc", tq.String, {name = tq.String, lvl = tq.Integer}, {
    {ID = "42", NAME = "s42", LVL = 1}, {ID = "s1", NAME = "ss1", LVL = 3}})
  W.Deal, W.deal = base("Deal", tq.Integer, {aid = tq.Integer | nil, isu = tq.Bool | nil, amt = tq.Integer | nil, day = tq.Integer | nil, tag = tq.String | nil}, {
    {ID = 1, AID = 42, ISU = true, AMT = 10, DAY = 1, TAG = "a"},
    {ID = 2, AID = 42, ISU = false, AMT = 20, DAY = 1, TAG = "b"},
    {ID = 3, AID = 42, ISU = false, AMT = 30, DAY = 2},
    {ID = 4, AID = 7, ISU = true, AMT = 40, DAY = 2, TAG = "a"},
    {ID = 5, AID = 99, ISU = true, AMT = 50, DAY = 3, TAG = "a"},
    {ID = 6, ISU = false, AMT = 60, DAY = 3, TAG = "b"},
    {ID = 7, AID = 8, AMT = 70, TAG = "all"},
    {ID = 8, AID = 7, ISU = false, AMT = 5, DAY = 1, TAG = "a"},
    {ID = 9, AID = 1, ISU = true, DAY = 2}})
  local deal, user, bot = W.deal, W.user, W.bot
  W.ref = deal.isu:choose(user.id.key[1]:inverse(deal.aid), bot.id.key[1]:inverse(deal.aid))
  return W
end
