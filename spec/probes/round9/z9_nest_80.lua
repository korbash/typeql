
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
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(50), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(51), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(52), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(53), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(54), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(55), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(56), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(57), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(58), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(59), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(60), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(61), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(62), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(63), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(64), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(65), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(66), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(67), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(68), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(69), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(70), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(71), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(72), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(73), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(74), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(75), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(76), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(77), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(78), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(79), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(80), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(81), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(82), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(83), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(84), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(85), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(86), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(87), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(88), e:lower()}, default = e}
e = P:case{{p.c:eq(1), e:upper()}, {p.v:gt(89), e:lower()}, default = e}
local out = P:with_namespace(O)
out.identifier = p.id.key[1]
out.x = e
return out
