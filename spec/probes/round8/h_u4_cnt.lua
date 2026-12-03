local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
s.A = G:filter(g.ok:and_(g.k:eq(1)))
s.B = G:filter(g.ok:and_(g.k:eq(3)))
s.U = s.A | s.B
local u = s.U:with_namespace(s)
local I = u.k:image{"k"}
I.n = s.U:count{by = u.k}
I.d = u.ds:to_date():max{by = u.k}
return I
