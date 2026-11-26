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
local Deal, deal = base("Deal", tq.Integer, {aid = tq.Integer | nil, variant = tq.String}, {
  {ID = 1, AID = 42, VARIANT = "user"},
  {ID = 2, AID = 42, VARIANT = "bot"},
  {ID = 3, AID = 42, VARIANT = "bot"},
  {ID = 4, AID = 9007199254740993, VARIANT = "user"},
  {ID = 5, AID = 9007199254740993, VARIANT = "bot"},
  {ID = 6, VARIANT = "user"},
})
local ref = Deal:case{
  {deal.variant:eq("user"), user.id:inverse(deal.aid)},
  {deal.variant:eq("bot"), bot.id:inverse(deal.aid)},
}
local img = ref:image{"actor"}
O:with_fields_in(O).Actors = img
local out = O.Actors:with_namespace(O)
out.cnt = Deal:count{by = ref}
out.email = out.actor.email
out.kind = out.actor.kind_name
out.is_bot = out.actor:is(Bot)
out.aid = out:case{{out:is(User), user.id}, {out:is(Bot), bot.id}}
return out
