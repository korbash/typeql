local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.Person = tq.dimension()
local Person = n.Person:with_namespace(n)
Person:declare("uid", tq.String, {inverse = true})
Person:declare("id", tq.Integer, {inverse = true})
Person:declare("name", tq.String)
n.Member = tq.dimension(n.Person)
n.Order = tq.dimension()
local Order = n.Order:with_namespace(n)
Order:declare("id", tq.Integer, {inverse = true})
Order:declare("buyer", n.Member | nil)
local m = n.Member:materialized_as{database = "fixture", table = "MT_MEMBERS"}
m.ID = m.id
m.UID = m.uid
m.NAME = m.name
w.MEMBERS = m
n.Member:require_storage{from = {w.MEMBERS}}
local t = n.Order:materialized_as{database = "fixture", table = "MT_ORDERS"}
t.ID = t.id
t.BUYER = t.buyer.uid
w.ORDERS = t
n.Order:require_storage{from = {w.ORDERS}}
-- name is declared on Person and read on the member an order's buyer
-- finds: the record of the stored subset Member promises it (MEMBERS).
-- Buyer "a" is no member: no fact, null.
local o = n.Order:with_namespace(O)
o.id = Order.id
o.name = Order.buyer.name
return o
