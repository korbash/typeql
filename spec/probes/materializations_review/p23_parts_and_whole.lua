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
local pa = n.Deal:filter(Deal.kind:eq(ka)):materialized_as{database = "fixture", table = "MR_DEALS_KA"}
pa.ID = Deal.id
pa.AMOUNT = Deal.amount
pa.NOTE = Deal.note
w.KA = pa
local pb = n.Deal:filter(Deal.kind:eq(kb)):materialized_as{database = "fixture", table = "MR_DEALS_KB"}
pb.ID = Deal.id
pb.AMOUNT = Deal.amount
pb.NOTE = Deal.note
w.KB = pb
local d = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
d.ID = Deal.id
d.KIND = Deal.kind
w.Z_DEALS = d
-- A whole table and two parts: amount and note only in the parts. Each part
-- is a left join; outside a part amount does not follow from its filter.
Deal:require_storage{from = {w.KA, w.KB, w.Z_DEALS}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.kind = Deal.kind
return o
