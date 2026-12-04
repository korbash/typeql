
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.c, p.b}, {p.c, p.b}, default = p.e}
n[2] = P:case{{p.c, q}, {n[1], q2}}
n[3] = n[1]:choose(n[1], n[1])
n[4] = P:case{{n[3], q}, {n[3], q2}}
n[5] = n[4]:coalesce(q2, D0)
n[6] = n[3]:or_(p.c)
n[7] = P:case{{n[6], p.x}, default = p.y}
n[8] = p.c:choose(n[5], n[5])
n[9] = (p.x - n[7])
n[10] = n[9]:gt(4)
n[11] = n[3]:choose(p.y, n[9])
n[12] = P:case{{p.e, n[8]}, {n[10], n[8]}}
n[13] = P:case{{n[3], n[1]}, {n[10], n[1]}}
n[14] = n[8]:coalesce(q2, D0)
n[15] = n[10]:choose(n[12], n[12])
n[16] = n[7]:coalesce(p.y, 0)
n[17] = n[13]:eq(p.c)
n[18] = n[15]:coalesce(q2, D0)
n[19] = n[14]:eq(J2)
n[20] = n[18]:to_month()
n[21] = n[19]:and_(n[1])
n[22] = (n[9] * 2)
n[23] = n[21]:eq(n[21])
n[24] = n[18]:to_month()
n[25] = n[17]:coalesce(n[19])
n[26] = n[13]:coalesce(p.b)
n[27] = n[21]:choose(p.b, n[25])
n[28] = n[21]:choose(n[15], n[24])
n[29] = n[16]:eq(n[11])
n[30] = n[27]:choose(n[14], q2)
n[31] = n[11]:gt(4)
n[32] = (n[9] + n[22])
n[33] = n[25]:choose(n[11], n[32])
n[34] = n[23]:choose(n[30], n[24])
n[35] = n[31]:choose(n[33], n[22])
n[36] = n[33]:eq(n[35])
n[37] = n[36]:not_()
n[38] = n[6]:choose(n[16], n[35])
n[39] = n[34]:to_month()
n[40] = n[27]:choose(n[35], n[7])
n[41] = n[11]:eq(p.x)
n[42] = n[37]:choose(n[29], n[41])
n[43] = n[42]:choose(n[30], n[5])
n[44] = n[39]:coalesce(n[34], D0)
n[45] = n[42]:coalesce(n[42])
n[46] = n[44]:to_month()
n[47] = n[34]:coalesce(n[44], D0)
n[48] = n[39]:coalesce(n[46], D0)
local o = m.view(P:filter(n[23]))
o.o1 = n[45]
o.o2 = n[40]
o.o3 = n[48]
o.o4 = n[37]
return o
