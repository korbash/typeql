local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local User, user = base("User", tq.Integer, {email = tq.String}, {
  {ID = 42, EMAIL = "u42"}, {ID = 9007199254740993, EMAIL = "ubig"}})
local Bot, bot = base("Bot", tq.Integer, {kind_name = tq.String}, {
  {ID = 42, KIND_NAME = "b42"}, {ID = 9007199254740992, KIND_NAME = "bbig"}})
O:with_fields_in(O).Actors = tq.one_of{User, Bot}
local out = O.Actors:with_namespace(O)
out.aid = out:case{{out:is(User), user.id}, {out:is(Bot), bot.id}}
out.email = user.email
out.kind = bot.kind_name
out.is_bot = out:is(Bot)
local t = tq.Unit:with_namespace(tq.file_namespace("tot"))
return out
