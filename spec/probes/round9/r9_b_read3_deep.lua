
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
out.z = P:case{{P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("jan2"), P:case{{p.ok, cn(p.ds:to_date()).name}}:upper()}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}:eq("JAN2"), P:case{{p.ok, cn(p.ds:to_date()).name}}}, default = "q"}
return out
