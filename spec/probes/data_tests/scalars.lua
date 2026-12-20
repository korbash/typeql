-- Value types on one table: String(Date), String(Number), String(Integer),
-- NonZeroNumber, a literal union, Integer in a numeric t:row column, a
-- nullable property (no not_null test) and an injective e-mail.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
local a, b = tq.value(tq.String, "a"), tq.value(tq.String, "b")
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)
User.identifier = User.id.key[1]
User:declare("email", tq.String, {inverse = true})
User:declare("born", tq.String(tq.Date))
User:declare("num", tq.String(tq.Number))
User:declare("int", tq.String(tq.Integer))
User:declare("nz", tq.NonZeroNumber)
User:declare("kind", a | b)
User:declare("note", tq.String | nil)
User:declare("level", tq.Number)
local u = n.User:materialized_as{database = "fixture", table = "RV_USERS"}
local row = u:row{LVL = tq.Integer | nil}
u.ID = User.id.key[1]
u.EMAIL = User.email
u.BORN = User.born
u.NUM = User.num
u.INT = User.int
u.NZ = User.nz
u.KIND = User.kind
u.NOTE = User.note
u[row.LVL:coalesce(0)] = User.level
w.USERS = u
User:require_storage{from = {w.USERS}}
n.Note = tq.dimension{key = tq.Integer}
local Note = n.Note:with_namespace(n)
Note.identifier = Note.id.key[1]
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id.key[1]
w.NOTES = notes
return n.Note
