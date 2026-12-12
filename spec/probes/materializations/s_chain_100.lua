local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.S = tq.dimension()
local S = n.S:with_namespace(n)
S:declare("id", tq.Integer, {inverse = true})
S:declare("a", tq.Integer)
local b = n.S:materialized_as{database = "fixture", table = "MS_GROWTH"}
b.ID = S.id
b.A = S.a
w.B_INPUTS = b
local t = n.S:materialized_as{database = "fixture", table = "MS_GROWTH"}
t.ID = S.id
local size = 100
local c = S.a + 1
t.C001 = c
for k = 2, size do
  c = c + 1
  t[string.format("C%03d", k)] = c
end
w.A_STORED = t
-- A chain of 100 stored scalar formulas, each the input of the next: the
-- last one is read from A_STORED (first by name), the chain is not walked.
S:require_storage{from = {w.A_STORED, w.B_INPUTS}}
local o = n.S:with_namespace(O)
o.id = S.id
o.chain = c
return o
