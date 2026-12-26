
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
out.c10 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q10"), 10}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c11 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q11"), 11}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c12 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q12"), 12}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c13 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q13"), 13}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c14 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q14"), 14}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c15 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q15"), 15}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c16 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q16"), 16}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c17 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q17"), 17}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c18 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q18"), 18}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c19 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q19"), 19}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c20 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q20"), 20}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c21 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q21"), 21}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c22 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q22"), 22}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c23 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q23"), 23}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c24 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q24"), 24}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c25 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q25"), 25}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c26 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q26"), 26}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c27 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q27"), 27}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c28 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q28"), 28}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c29 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q29"), 29}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c30 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q30"), 30}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c31 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q31"), 31}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c32 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q32"), 32}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c33 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q33"), 33}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c34 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q34"), 34}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c35 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q35"), 35}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c36 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q36"), 36}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c37 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q37"), 37}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c38 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q38"), 38}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
out.c39 = P:case{{P:case{{p.ok, cn(p.ds:to_date()).name}}:eq("q39"), 39}, default = P:case{{p.ok, cn(p.ds:to_date()).name}}}
return out
