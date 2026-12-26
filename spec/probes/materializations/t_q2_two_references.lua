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
Order:declare("seller", n.Member | nil)
local m = n.Member:materialized_as{database = "fixture", table = "MT_MEMBERS"}
m.ID = m.identifier
m.UID = m.id.key[1]
m.NAME = m.name
w.MEMBERS = m
n.Member:require_storage{from = {w.MEMBERS}}
local t = n.Order:materialized_as{database = "fixture", table = "MT_ORDERS2"}
t.ID = t.id.key[1]
t.BUYER = t.buyer.id.key[1]
t.SELLER = t.seller.id.key[1]
w.ORDERS = t
n.Order:require_storage{from = {w.ORDERS}}
-- Person.name (Person has no table) read on the members two references
-- find; a null reference and a uid outside Member give null.
local o = n.Order:with_namespace(O)
o.identifier = Order.id.key[1]
o.buyer_name = Order.buyer.name
o.seller_name = Order.seller.name
return o
