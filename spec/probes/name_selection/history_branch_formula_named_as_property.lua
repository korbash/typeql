local s = tq.namespace("s")
tq.use(s)
tq.set_default_namespace(s)
local State = tq.history{id = tq.Integer, revision = tq.Integer}
local First, Bad = State(1), State("error")
First:declare("note", tq.String)
Bad:declare("amount", tq.Integer | nil)
-- `note` is a declared property of the first branch and a formula of the
-- error branch: two functions under one name on the history.
Bad.note = "broken"
s.Past = tq.one_of{First, Bad, State("deleted")}
return s.Past
