local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("w3")(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local out = G:with_namespace(O)
out.id = g.id
out.c001 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 1}}}
out.c002 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 2}}}
out.c003 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 3}}}
out.c004 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 4}}}
out.c005 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 5}}}
out.c006 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 6}}}
out.c007 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 7}}}
out.c008 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 8}}}
out.c009 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 9}}}
out.c010 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 10}}}
out.c011 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 11}}}
out.c012 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 12}}}
out.c013 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 13}}}
out.c014 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 14}}}
out.c015 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 15}}}
out.c016 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 16}}}
out.c017 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 17}}}
out.c018 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 18}}}
out.c019 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 19}}}
out.c020 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 20}}}
out.c021 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 21}}}
out.c022 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 22}}}
out.c023 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 23}}}
out.c024 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 24}}}
out.c025 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 25}}}
out.c026 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 26}}}
out.c027 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 27}}}
out.c028 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 28}}}
out.c029 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 29}}}
out.c030 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 30}}}
out.c031 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 31}}}
out.c032 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 32}}}
out.c033 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 33}}}
out.c034 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 34}}}
out.c035 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 35}}}
out.c036 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 36}}}
out.c037 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 37}}}
out.c038 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 38}}}
out.c039 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 39}}}
out.c040 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 40}}}
out.c041 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 41}}}
out.c042 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 42}}}
out.c043 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 43}}}
out.c044 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 44}}}
out.c045 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 45}}}
out.c046 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 46}}}
out.c047 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 47}}}
out.c048 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 48}}}
out.c049 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 49}}}
out.c050 = G:case{{g.ok, tq.tuple{a = (g.a / g.z), b = g.at:to_timezone(g.zone):to_day(), i = 50}}}
return out
