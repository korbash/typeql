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
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("code", tq.String, {inverse = true})
Deal:declare("amount", tq.Number)
Deal:declare("note", tq.String | nil)
local a = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS_RAW"}
local ar = a:row{AMT = tq.Number | nil, N = tq.String | nil}
a.ID = Deal.id
a[ar.AMT:coalesce(0)] = Deal.amount
a[ar.N] = Deal.note
w.A_RAW = a
local b = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
local br = b:row{AMOUNT = tq.Number | nil, NOTE = tq.String | nil}
b.ID = Deal.id
b.CODE = Deal.code
b[br.AMOUNT:coalesce(0)] = Deal.amount
b[br.NOTE] = Deal.note
w.B_DEALS = b
Deal:require_storage{from = {w.A_RAW, w.B_DEALS}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.code = Deal.code
o.amount = Deal.amount
o.note = Deal.note
return o
