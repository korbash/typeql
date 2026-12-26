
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
out.c0 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q0"), 0}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c1 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q1"), 1}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c2 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q2"), 2}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c3 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q3"), 3}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c4 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q4"), 4}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c5 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q5"), 5}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c6 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q6"), 6}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c7 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q7"), 7}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c8 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q8"), 8}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c9 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q9"), 9}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
return out
