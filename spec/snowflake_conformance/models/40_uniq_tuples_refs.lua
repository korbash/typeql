local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local User, user = base("User", tq.Integer, {email = tq.String}, {{ID = 42, EMAIL = "u"}})
local Bot, bot = base("Bot", tq.Integer, {kind_name = tq.String}, {{ID = 42, KIND_NAME = "b"}})
local D, d = base("D", tq.Integer, {b = tq.Integer | nil, day = tq.String | nil, isu = tq.Bool}, {
  {ID = 1, B = 42, DAY = "d1", ISU = true},
  {ID = 2, B = 42, DAY = "d1", ISU = false},
  {ID = 3, DAY = "d1", ISU = true},
  {ID = 4, ISU = true},
  {ID = 5, ISU = false},
})
local ref = d.isu:choose(user.id:inverse(d.b), bot.id:inverse(d.b))
local out = tq.Unit:with_namespace(O)
out.u_tuple = tq.tuple(d.b, d.day):uniq()
out.u_ref = ref:uniq()
out.u_b = d.b:uniq()
out.n = D:count()
return out
