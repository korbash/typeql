local s = tq.namespace("s")
local f = tq.namespace("f")
local dwh = tq.namespace("dwh")
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local First, Bad = State(1), State("error")
First:with_namespace(f):declare("amount", tq.Integer)
Bad:with_namespace(f):declare("amount", tq.Integer | nil)
-- Several formulas of two local branches read on the stored history: the
-- label of the state decides the branch, whatever the number of fields.
for i = 1, 2 do
  First["a" .. i] = First:with_namespace(f).amount + i
  Bad["b" .. i] = Bad:with_namespace(f).amount + i
end
s:with_fields_in(f).Past = tq.one_of{First, Bad, State("deleted")}
local Past = s.Past:with_namespace(f)
local t = tq.catalog{schema = s.Past, rows = {
  {ID = 1, REVISION = 1, VERSION = 1, AMOUNT = 10},
  {ID = 1, REVISION = 2, VERSION = -2, AMOUNT = 20},
  {ID = 1, REVISION = 3}}}
t.ID = Past.key.id.key[1]
t.REVISION = Past.revision
t.VERSION = Past.version
t.AMOUNT = Past.amount
dwh.PAST = t
local O = tq.file_namespace("output")
local out = s.Past:with_namespace(O)
out.key = Past.key.id.key[1]
out.revision = Past.revision
for i = 1, 2 do
  out["a" .. i] = Past["a" .. i]
  out["b" .. i] = Past["b" .. i]
end
return out
