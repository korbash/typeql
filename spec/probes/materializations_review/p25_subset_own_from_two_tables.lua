local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)
User.identifier = User.id.key[1]
User:declare("country", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "MR_USERS"}
u.ID = User.id.key[1]
u.UID = tq.unused
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local ka, kb = tq.value(tq.String, "a"), tq.value(tq.String, "b")
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)
Deal.identifier = Deal.id.key[1]
Deal:declare("kind", ka | kb)
Deal:declare("amount", tq.Number)
Deal:declare("note", tq.String | nil)
local a = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
a.ID = Deal.id.key[1]
a.KIND = Deal.kind
a.AMOUNT = Deal.amount
a.NOTE = Deal.note
w.DEALS = a
Deal:require_storage{from = {w.DEALS}}
n.Big = n.Deal:filter(Deal.amount:gt(25))
local big = n.Big:with_namespace(n)
local s = n.Big:materialized_as{database = "fixture", table = "MR_DEALS_BIG"}
s.ID = Deal.id.key[1]
s.AMOUNT = Deal.amount
s.NOTE = tq.unused
s.TAG = tq.unused
w.BIG_A = s
local t = n.Big:materialized_as{database = "fixture", table = "MR_DEALS_BIG"}
t.ID = Deal.id.key[1]
t.AMOUNT = tq.unused
t.NOTE = Deal.note
t.TAG = tq.unused
w.BIG_B = t
local k = n.Big:materialized_as{database = "fixture", table = "MR_DEALS_BIG"}
k.ID = Deal.id.key[1]
k.AMOUNT = tq.unused
k.NOTE = tq.unused
k.TAG = tq.unused
w.BIG_C = k
n.Big:with_namespace(n:only{"identifier", "amount", "note"}):require_storage{from = {w.BIG_A, w.BIG_B, w.BIG_C}}
local o = n.Big:with_namespace(O)
o.identifier = Deal.id.key[1]
o.amount = Deal.amount
o.note = Deal.note
return o
