local s = tq.namespace("s")
local a, b = tq.use("a"), tq.use("b")
tq.set_default_namespace(s)
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local First = State(1)
s.Past = tq.one_of{State(2), State("deleted")}
s.First = First
s.First:with_namespace(a):declare("amount", tq.Integer)
s.First:with_namespace(b):declare("amount", tq.String)
local O = tq.file_namespace("output")
-- Two namespaces declare two independent properties of one branch under
-- one name. Both are visible here and their domains are equal, so the
-- unqualified read is ambiguous. The qualified read names its property.
local out = s.First:with_namespace(O)
out.x = s.First.amount
out.chosen = s.First:with_namespace(b).amount
return out
