
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
local e = P:case{{p.ok, cn(p.ds:to_date()).name}}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(10), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(11), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(12), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(13), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(14), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(15), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(16), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(17), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(18), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(19), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(20), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(21), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(22), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(23), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(24), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(25), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(26), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(27), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(28), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(29), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(30), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(31), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(32), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(33), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(34), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(35), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(36), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(37), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(38), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(39), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(40), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(41), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(42), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(43), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(44), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(45), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(46), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(47), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(48), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(49), e:lower()}, default = e}
local out = P:with_namespace(O)
out.identifier = p.id.key[1]
out.x = e
return out
