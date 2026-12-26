
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
s.A0 = P:filter(p.v:eq(0):or_(p.ok:and_(p.c:eq(1))))
s.A1 = P:filter(p.v:eq(1):or_(p.ok:and_(p.c:eq(2))))
s.A2 = P:filter(p.v:eq(2):or_(p.ok:and_(p.c:eq(3))))
s.A3 = P:filter(p.v:eq(3):or_(p.ok:and_(p.c:eq(1))))
s.A4 = P:filter(p.v:eq(4):or_(p.ok:and_(p.c:eq(2))))
s.A5 = P:filter(p.v:eq(5):or_(p.ok:and_(p.c:eq(3))))
s.A6 = P:filter(p.v:eq(6):or_(p.ok:and_(p.c:eq(1))))
s.A7 = P:filter(p.v:eq(7):or_(p.ok:and_(p.c:eq(2))))
s.A8 = P:filter(p.v:eq(8):or_(p.ok:and_(p.c:eq(3))))
s.A9 = P:filter(p.v:eq(9):or_(p.ok:and_(p.c:eq(1))))
s.U = s.A0 | s.A1 | s.A2 | s.A3 | s.A4 | s.A5 | s.A6 | s.A7 | s.A8 | s.A9
local u = s.U:with_namespace(s)
local out = s.U:with_namespace(O)
out.identifier = u.id.key[1]
out.x = cn(s.U:case{{u.ok, u.ds:to_date()}}).name
return out
