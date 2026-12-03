local tq = require("typeql")
local f = require("u16")({{tag = "i", kind = "int", table = "T_INT"}, {tag = "j", kind = "int", table = "T_INT2"}}, {no_from = true})
local p = f.probe
f.target:declare("extra", tq.Integer | nil)
local w = f.Target:materialized_as{database = "fixture", table = "T_IJ", key = {"TAG", "ID"}}
w.TAG = f.target.id.source
w.ID = f.target.id.native
w.VALUE = f.target.extra
f.physical.T_W = w
f.target:from{f.physical.T_INT, f.physical.T_INT2, f.physical.T_W}
return f.show{v = f.fact(p.tag, p.n).value, x = f.fact(p.tag, p.n).extra}
