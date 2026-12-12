local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "MR_USERS"}
u.ID = User.id
u.UID = tq.unused
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local ka, kb = tq.value(tq.String, "a"), tq.value(tq.String, "b")
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("kind", ka | kb)
Deal:declare("amount", tq.Number)
Deal:declare("note", tq.String | nil)
local a = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
a.ID = Deal.id
a.KIND = Deal.kind
a.AMOUNT = Deal.amount
w.A_DEALS = a
local b = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS_CODES"}
b.ID = Deal.id
b.CODE = tq.unused
b.NOTE = Deal.note
w.B_NOTES = b
Deal:require_storage{from = {w.A_DEALS, w.B_NOTES}}
n.Big = n.Deal:filter(Deal.amount:gt(25))
local o = n.Big:with_namespace(O)
o.id = Deal.id
o.note = Deal.note
return o
