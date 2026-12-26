-- A subset selected by presence of a reference stored by its key in a table
-- that also holds rows without it. Presence of a reference is not a
-- condition on the key column alone (the key must also belong to the
-- target), so the author gives the row condition; it reads the stored key
-- before the subset's promise about the reference applies.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.User = tq.dimension{key = tq.Integer}
local user = s.User:with_namespace(s)
local users = s.User:materialized_as{database = "fixture", table = "NR_USERS", key = {"ID"}}
users.ID = user.id.key[1]
dwh.NR_USERS = users
user:require_storage{from = {dwh.NR_USERS}}
s.Deal = tq.dimension{key = tq.Integer}
local deal = s.Deal:with_namespace(s)
deal:declare("buyer", s.User | nil)
s.Bought = s.Deal:filter(deal.buyer:is_not())
local bought = s.Bought:with_namespace(s)
local t = s.Bought:materialized_as{database = "fixture", table = "NR_DEALS", key = {"ID"}}
t.ID = deal.id.key[1]
t.BUYER = deal.buyer.id.key[1]
t:with_inverse(function(rows) return rows:filter(rows.BUYER:is_not()) end)
dwh.NR_DEALS = t
bought:require_storage{from = {dwh.NR_DEALS}}
local out = s.Bought:with_namespace(O)
out.identifier = deal.id.key[1]
out.buyer = bought.buyer
out.buyer_key = bought.buyer.id.key[1]
return out
