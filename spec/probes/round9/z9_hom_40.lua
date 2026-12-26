
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w9").build(s, dwh)
local P, p, Cal, cal, Num, num = W.P, W.p, W.Cal, W.cal, W.Num, W.num
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local function nn(k) return num.id.key[1]:inverse(k):with_namespace(s) end
local out = P:with_namespace(O)
out.identifier = p.id.key[1]
out.x = P:case{{p.ok:and_(p.v:ne(100)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(101)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(102)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(103)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(104)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(105)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(106)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(107)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(108)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(109)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(110)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(111)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(112)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(113)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(114)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(115)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(116)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(117)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(118)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(119)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(120)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(121)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(122)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(123)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(124)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(125)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(126)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(127)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(128)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(129)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(130)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(131)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(132)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(133)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(134)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(135)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(136)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(137)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(138)), cn(p.ds:to_date()).name}, {p.ok:and_(p.v:ne(139)), cn(p.ds:to_date()).name}, default = "d"}
return out
