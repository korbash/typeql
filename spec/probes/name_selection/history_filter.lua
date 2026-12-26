local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local First, Second = State(1), State(2)
First:declare("amount", tq.Integer)
Second:declare("amount", tq.Integer | nil)
Second:declare("note", tq.String)
s.First, s.Second = First, Second
s.Past = tq.one_of{First, Second, State("deleted")}
local Past = s.Past
local t = tq.catalog{schema = Past, rows = {
  {ID = 1, REVISION = 1, VERSION = 1, AMOUNT = 10},
  {ID = 1, REVISION = 2, VERSION = 2, AMOUNT = 20, NOTE = "second"},
  {ID = 1, REVISION = 3},
  {ID = 2, REVISION = 1, VERSION = 2, NOTE = "empty"},
  {ID = 3, REVISION = 5, VERSION = 1, AMOUNT = 0}}}
t.ID = Past.key.id.key[1]
t.REVISION = Past.revision
t.VERSION = Past.version
t.AMOUNT = Past.amount
t.NOTE = Past.note
dwh.PAST = t
local O = tq.file_namespace("output")
-- `amount` is visible on both branches, on the history and on its filter.
-- All four are carriers of one property and never compete: a filter of the
-- history reads it like the history does, with null on a deleted state.
s.Late = Past:filter(Past.revision:gt(1))
local out = s.Late:with_namespace(O)
out.key = s.Late.key.id.key[1]
out.revision = s.Late.revision
out.amount = s.Late.amount
out.note = s.Late.note
return out
