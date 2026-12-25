local s = tq.namespace("s")
local f = tq.namespace("f")
local dwh = tq.namespace("dwh")
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local First, Bad = State(1), State("error")
First:with_namespace(f):declare("amount", tq.Integer)
Bad:with_namespace(f):declare("amount", tq.Integer | nil)
-- A formula prepared on a local branch before the union is a field of the
-- union like the declared properties: null on the states of other branches.
Bad.reason = Bad:case{{Bad:with_namespace(f).amount:is(), "absent"}, default = "present"}
First.double = First:with_namespace(f).amount * 2
s:with_fields_in(f).Past = tq.one_of{First, Bad, State("deleted")}
local Past = s.Past:with_namespace(f)
local t = tq.catalog{schema = s.Past, rows = {
  {ID = 1, REVISION = 1, VERSION = 1, AMOUNT = 10},
  {ID = 1, REVISION = 2, VERSION = -2, AMOUNT = 20},
  {ID = 1, REVISION = 3},
  {ID = 2, REVISION = 1, VERSION = -2},
  {ID = 3, REVISION = 5, VERSION = 1, AMOUNT = 0}}}
t.ID = Past.key.id.key[1]
t.REVISION = Past.revision
t.VERSION = Past.version
t.AMOUNT = Past.amount
dwh.PAST = t
local O = tq.file_namespace("output")
local out = s.Past:with_namespace(O)
out.key = Past.key.id.key[1]
out.revision = Past.revision
out.reason = Past.reason
out.double = Past.double
return out
