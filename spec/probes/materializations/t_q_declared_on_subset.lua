local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.Person = tq.dimension{key = tq.String}
local Person = n.Person:with_namespace(n)
Person.uid = Person.id.key[1]
Person:declare("identifier", tq.Integer, {inverse = true})
Person:declare("name", tq.String)
n.Member = tq.dimension(n.Person)
n.Order = tq.dimension{key = tq.Integer}
local Order = n.Order:with_namespace(n)

Order:declare("buyer", n.Member | nil)
local m = n.Member:materialized_as{database = "fixture", table = "MT_MEMBERS"}
m.ID = m.identifier
m.UID = m.id.key[1]
m.NAME = m.name
w.MEMBERS = m
n.Member:require_storage{from = {w.MEMBERS}}
local t = n.Order:materialized_as{database = "fixture", table = "MT_ORDERS"}
t.ID = t.id.key[1]
t.BUYER = t.buyer.id.key[1]
w.ORDERS = t
n.Order:require_storage{from = {w.ORDERS}}
-- name is declared on Person and read on the member an order's buyer
-- finds: the record of the stored subset Member promises it (MEMBERS).
-- Buyer "a" is no member: no fact, null.
local o = n.Order:with_namespace(O)
o.identifier = Order.id.key[1]
o.name = Order.buyer.name
return o
