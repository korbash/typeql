
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "bad", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "bad", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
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
n[1] = p.b:choose(p.x, p.y)
n[2] = p.c:eq(p.e)
n[3] = P:case{{p.e, n[2]}, {p.b, p.b}, default = p.b}
n[4] = n[2]:and_(n[3])
n[5] = P:case{{n[3], p.e}, {p.b, n[3]}}
n[6] = n[5]:eq(n[5])
n[7] = p.x:coalesce(p.x, 0)
n[8] = n[6]:choose(n[5], n[5])
n[9] = q2:coalesce(q, D0)
n[10] = P:case{{n[8], n[5]}, {p.c, n[8]}}
n[11] = n[9]:coalesce(n[9], D0)
n[12] = n[9]:coalesce(n[11], D0)
n[13] = n[8]:and_(n[8])
n[14] = n[13]:eq(n[5])
n[15] = n[8]:and_(n[3])
n[16] = P:case{{n[15], q}, {n[13], q2}}
n[17] = n[15]:coalesce(n[15])
n[18] = n[17]:coalesce(p.e)
n[19] = n[18]:choose(n[16], n[16])
n[20] = n[18]:choose(n[1], p.y)
n[21] = n[17]:choose(n[17], n[15])
n[22] = n[16]:to_month()
n[23] = (n[7] * 3)
n[24] = n[22]:coalesce(n[22], D0)
n[25] = n[13]:and_(n[21])
n[26] = n[25]:or_(n[3])
n[27] = n[20]:eq(n[23])
n[28] = n[19]:eq(J1)
n[29] = n[25]:choose(n[24], n[19])
n[30] = (n[20] - 1)
n[31] = n[26]:not_()
n[32] = n[21]:eq(n[25])
n[33] = P:case{{n[25], n[29]}, {n[25], n[29]}}
n[34] = n[14]:eq(n[27])
n[35] = n[33]:eq(J2)
n[36] = n[33]:eq(J2)
n[37] = n[34]:choose(n[19], n[24])
n[38] = n[35]:eq(n[31])
n[39] = (n[1] - 3)
n[40] = n[37]:eq(J1)
n[41] = n[37]:to_month()
n[42] = n[13]:or_(n[35])
n[43] = n[42]:eq(n[40])
n[44] = P:case{{n[40], n[42]}, {n[43], n[21]}, default = n[42]}
out.o1 = n[44]
out.o2 = n[39]
out.o3 = n[41]
out.o4 = n[34]
return out
