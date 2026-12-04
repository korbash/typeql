
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.c:choose(p.e, p.b)
n[2] = P:case{{n[1], q2}, {p.e, q}}
n[3] = n[1]:not_()
n[4] = q2:to_month()
n[5] = p.b:choose(p.y, p.x)
n[6] = P:case{{n[3], n[2]}, {p.c, n[2]}}
n[7] = n[1]:and_(n[1])
n[8] = p.c:or_(n[1])
n[9] = n[6]:to_month()
n[10] = n[8]:eq(n[1])
n[11] = n[8]:choose(n[4], q2)
n[12] = n[11]:to_month()
n[13] = p.x:gt(-2)
n[14] = p.c:choose(n[4], n[6])
n[15] = P:case{{n[13], n[1]}, {n[3], n[13]}, default = p.c}
n[16] = P:case{{n[7], n[15]}, {p.c, n[7]}, default = p.b}
n[17] = n[16]:coalesce(n[8])
n[18] = n[5]:gt(-1)
n[19] = P:case{{n[16], n[3]}, {n[16], n[18]}, default = n[16]}
n[20] = n[19]:coalesce(n[19])
n[21] = (p.x * 2)
n[22] = P:case{{p.c, n[4]}, {n[18], n[11]}}
n[23] = n[19]:choose(n[20], n[19])
n[24] = n[23]:coalesce(n[23])
n[25] = n[24]:or_(n[24])
n[26] = n[25]:or_(n[20])
n[27] = p.x:eq(p.x)
n[28] = n[13]:eq(n[15])
n[29] = n[15]:not_()
n[30] = n[4]:eq(J1)
n[31] = n[29]:eq(p.e)
n[32] = n[5]:eq(p.y)
n[33] = q:coalesce(n[14], D0)
n[34] = n[21]:gt(2)
n[35] = (n[21] + n[5])
n[36] = n[34]:eq(n[28])
n[37] = n[5]:gt(-1)
n[38] = P:case{{n[34], n[21]}, default = p.y}
n[39] = n[30]:and_(n[36])
n[40] = P:case{{n[18], p.x}, default = n[38]}
n[41] = (n[40] * 2)
n[42] = n[34]:coalesce(n[36])
n[43] = n[21]:coalesce(n[21], 0)
n[44] = n[42]:choose(n[43], n[40])
n[45] = P:case{{n[23], n[35]}, default = n[40]}
n[46] = P:case{{n[34], n[11]}, {n[36], n[4]}}
n[47] = (n[44] * 2)
n[48] = n[39]:and_(n[39])
local o = m.view(P:filter(n[17]))
o.o1 = n[48]
o.o2 = n[47]
o.o3 = n[46]
o.o4 = n[16]
return o
