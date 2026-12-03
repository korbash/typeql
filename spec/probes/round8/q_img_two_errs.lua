local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local I = g.k:image{"k"}
I.b1 = g.a + "x"
I.b2 = g.ok:gt(true)
return I
