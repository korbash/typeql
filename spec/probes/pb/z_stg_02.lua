
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = (p.y - p.x)
n[2] = p.e:and_(p.b)
n[3] = p.e:eq(p.e)
n[4] = p.b:choose(q, q2)
n[5] = n[3]:coalesce(p.b)
n[6] = p.x:lag{order_by = p.id.key[1]}
n[7] = n[5]:or_(p.c)
n[8] = n[2]:choose(n[3], n[5])
n[9] = n[8]:choose(n[4], n[4])
n[10] = n[5]:choose(n[7], n[8])
n[11] = n[6]:sum{by = p.g}:at(p.g)
n[12] = n[10]:and_(n[10])
n[13] = q:eq(J3)
n[14] = n[9]:to_month()
n[15] = n[11]:gt(4)
n[16] = p.c:coalesce(n[13])
n[17] = n[16]:choose(q2, n[9])
n[18] = n[13]:not_()
n[19] = n[10]:eq(n[12])
n[20] = n[14]:to_month()
n[21] = P:case{{n[13], n[11]}, default = n[6]}
n[22] = n[13]:choose(q2, n[20])
n[23] = n[12]:and_(n[3])
n[24] = (n[21] + 3)
n[25] = (n[24] + 1)
n[26] = n[24]:gt(4)
n[27] = n[6]:gt(-2)
n[28] = P:case{{n[23], n[16]}, {n[5], n[18]}, default = n[27]}
n[29] = n[11]:eq(n[25])
n[30] = n[1]:sum{by = p.g}:at(p.g)
n[31] = n[6]:eq(p.y)
n[32] = n[8]:coalesce(n[26])
n[33] = n[32]:and_(n[2])
n[34] = P:case{{n[16], n[32]}, {n[27], n[29]}, default = n[32]}
n[35] = n[32]:or_(n[19])
n[36] = (p.y + 1)
n[37] = P:case{{n[31], n[22]}}:max{by = p.g}:at(p.g)
n[38] = n[35]:or_(n[29])
n[39] = n[32]:coalesce(n[38])
n[40] = n[36]:gt(-1)
n[41] = n[24]:gt(3)
n[42] = n[1]:gt(0)
n[43] = n[39]:choose(n[42], n[38])
n[44] = n[37]:to_month()
n[45] = n[25]:eq(n[36])
n[46] = n[45]:eq(n[7])
n[47] = n[8]:and_(n[41])
n[48] = n[47]:coalesce(n[39])
n[49] = n[45]:or_(n[43])
n[50] = n[46]:not_()
n[51] = n[1]:gt(-1)
n[52] = P:case{{n[34], n[24]}, default = n[36]}
out.o1 = n[51]
out.o2 = n[52]
out.o3 = n[44]
out.o4 = n[8]
return out
