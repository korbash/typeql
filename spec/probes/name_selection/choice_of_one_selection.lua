-- Every value a choice can take is a fact of Selected, so a metric declared
-- on Selected applies to the choice as it does to each of its values.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local User, user = base("User", tq.Integer, {country = tq.String, rate = tq.Integer}, {
  {ID = 1, COUNTRY = "DE", RATE = 10},
  {ID = 2, COUNTRY = "DE", RATE = 20},
  {ID = 3, COUNTRY = "IT", RATE = 30}})
s.Selected = User:filter(user.country:eq("DE"))
s.Selected.tax = user.rate * 2
s.Other = User:filter(user.country:eq("IT"))
s.Deal = tq.dimension{key = tq.Integer}
local deal = s.Deal:with_namespace(s)
deal:declare("partner", s.Selected)
deal:declare("helper", s.Selected | nil)
deal:declare("rival", s.Other)
deal:declare("p", tq.Bool)
local t = tq.catalog{schema = s.Deal, rows = {
  {ID = 1, PARTNER = 1, RIVAL = 3, P = true},
  {ID = 2, PARTNER = 2, HELPER = 1, RIVAL = 3, P = true},
  {ID = 3, PARTNER = 1, HELPER = 2, RIVAL = 3, P = false},
  {ID = 4, PARTNER = 2, RIVAL = 3, P = false}}}
t.ID = deal.id.key[1]
t.PARTNER = deal.partner.id.key[1]
t.HELPER = deal.helper.id.key[1]
t.RIVAL = deal.rival.id.key[1]
t.P = deal.p
dwh.DEAL = t
local out = s.Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.either = deal.helper:coalesce(deal.partner).tax
out.case = s.Deal:case{{deal.p, deal.partner}, default = deal.helper}.tax
out.chosen = deal.p:choose(deal.partner, deal.helper).tax
out.same = deal.p:choose(deal.partner, deal.partner).tax
-- The rival is a fact of another selection: a choice between the two keeps
-- neither, and the metric of Selected is null where the rival is chosen.
out.mixed = deal.p:choose(deal.partner, deal.rival).tax
return out
