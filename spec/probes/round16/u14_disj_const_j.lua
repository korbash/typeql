local tq = require("typeql")
local f = require("u16")({{tags = {"i", "j"}, kind = "int", table = "T_IJ"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
return f.show{v = f.fact("j", f.key("int")).value}
