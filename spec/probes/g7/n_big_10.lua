
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "bad"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "bad"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.e:and_(p.c)
n[2] = (p.y - p.x)
n[3] = P:case{{p.e, p.c}, {p.e, p.c}}
n[4] = p.x:eq(n[2])
n[5] = P:case{{n[3], q}, {n[3], q}}
n[6] = p.e:eq(n[1])
n[7] = (n[2] - n[2])
n[8] = q2:to_month()
n[9] = n[7]:gt(4)
n[10] = q2:to_month()
n[11] = P:case{{p.c, n[9]}, {n[4], p.e}, default = n[9]}
n[12] = n[7]:coalesce(p.x, 0)
n[13] = n[11]:and_(p.e)
n[14] = n[3]:coalesce(n[9])
n[15] = p.x:coalesce(n[12], 0)
n[16] = P:case{{n[14], n[2]}, default = n[12]}
n[17] = P:case{{p.b, n[15]}, default = n[15]}
n[18] = n[5]:coalesce(n[10], D0)
n[19] = (n[15] * 3)
n[20] = n[19]:eq(n[12])
n[21] = n[16]:gt(-2)
n[22] = P:case{{n[6], n[19]}, default = n[16]}
n[23] = P:case{{n[21], n[18]}, {n[21], q}}
n[24] = p.y:gt(3)
n[25] = (n[22] - 1)
n[26] = n[8]:coalesce(n[10], D0)
n[27] = n[17]:eq(n[17])
n[28] = P:case{{n[27], n[26]}, {n[21], n[26]}}
n[29] = n[27]:and_(n[27])
n[30] = n[10]:coalesce(n[8], D0)
n[31] = (p.x * 3)
n[32] = n[10]:coalesce(n[30], D0)
n[33] = n[14]:choose(n[6], n[29])
n[34] = n[19]:eq(n[31])
n[35] = P:case{{n[34], p.x}, default = n[31]}
n[36] = n[27]:and_(n[34])
n[37] = n[19]:coalesce(n[35], 0)
n[38] = n[24]:and_(n[33])
n[39] = n[34]:eq(n[11])
n[40] = n[34]:coalesce(n[36])
n[41] = n[33]:choose(n[32], n[30])
n[42] = n[19]:coalesce(n[31], 0)
n[43] = (n[42] + n[31])
n[44] = n[39]:choose(n[31], n[43])
n[45] = n[33]:eq(p.e)
n[46] = P:case{{n[39], n[36]}, {n[33], n[45]}, default = n[45]}
n[47] = n[46]:choose(n[12], n[44])
n[48] = P:case{{n[36], n[46]}, {n[40], n[46]}}
n[49] = n[41]:to_month()
n[50] = (n[42] - 3)
n[51] = P:case{{n[38], n[40]}, {n[40], n[20]}}
n[52] = n[13]:and_(n[48])
n[53] = n[49]:eq(J2)
n[54] = n[50]:gt(-1)
n[55] = n[42]:coalesce(n[47], 0)
n[56] = P:case{{n[54], n[47]}, default = n[43]}
out.o1 = n[54]
out.o2 = n[56]
out.o3 = n[49]
out.o4 = n[48]
return out
