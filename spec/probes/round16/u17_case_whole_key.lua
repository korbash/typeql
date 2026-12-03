local tq = require("typeql")
local f = require("u16")({{tag = "d", kind = "deep", table = "T_DEEP"}, {tag = "i", kind = "int", table = "T_INT"}, {tag = "p", kind = "pair", table = "T_PAIR"}})
local p = f.probe
local key = f.Probe:case{
  {p.tag:eq("i"), tq.tuple{source = "i", native = p.n}},
  {p.tag:eq("p"), tq.tuple{source = "p", native = f.key("pair")}},
  {p.tag:eq("d"), tq.tuple{source = "d", native = f.key("deep")}},
}
return f.show{v = f.target.id:inverse(key):with_namespace(f.n).value}
