
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "bad", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = p.e:or_(p.c)
n[2] = p.c:not_()
n[3] = P:case{{n[2], q2}, {n[2], q}}
n[4] = P:case{{p.b, p.y}, default = p.y}
n[5] = n[4]:gt(0)
n[6] = n[2]:choose(q2, q)
n[7] = P:case{{n[1], n[6]}, {n[1], n[6]}}
n[8] = n[4]:gt(3)
n[9] = p.c:coalesce(n[5])
n[10] = n[4]:coalesce(p.y, 0)
n[11] = (n[10] * 3)
n[12] = P:case{{n[8], n[6]}, {p.b, n[7]}}
n[13] = P:case{{p.e, p.x}, default = n[4]}
n[14] = n[4]:gt(1)
n[15] = (n[4] - n[13])
n[16] = P:case{{n[14], n[7]}, {p.c, q2}}
n[17] = P:case{{n[8], n[2]}, {n[14], p.b}}
n[18] = n[3]:eq(J3)
n[19] = P:case{{n[9], n[8]}, {n[14], n[18]}, default = n[9]}
n[20] = n[13]:gt(1)
n[21] = n[16]:coalesce(n[16], D0)
n[22] = n[5]:or_(n[19])
n[23] = n[5]:choose(n[21], n[3])
n[24] = n[22]:eq(n[18])
n[25] = n[6]:coalesce(n[6], D0)
n[26] = p.e:coalesce(n[24])
n[27] = (n[15] * 3)
n[28] = P:case{{n[24], n[26]}, {n[24], n[24]}}
n[29] = n[24]:choose(n[16], n[12])
n[30] = n[4]:coalesce(n[13], 0)
n[31] = n[8]:choose(n[28], n[8])
n[32] = n[29]:to_month()
n[33] = P:case{{n[31], n[31]}, {n[31], n[2]}}
n[34] = n[16]:to_month()
n[35] = P:case{{n[33], n[27]}, default = n[30]}
n[36] = P:case{{n[26], n[33]}, {n[31], n[33]}, default = n[24]}
n[37] = n[15]:gt(-2)
n[38] = n[36]:and_(n[31])
n[39] = (n[27] + n[11])
n[40] = (n[39] * 2)
n[41] = (n[40] * 2)
n[42] = P:case{{n[38], n[23]}, {n[36], n[34]}}
n[43] = (n[35] + 1)
n[44] = (n[41] - 3)
n[45] = P:case{{n[37], n[29]}, {n[28], n[34]}}
n[46] = n[37]:choose(n[41], n[41])
n[47] = n[7]:to_month()
n[48] = n[46]:gt(0)
n[49] = n[9]:and_(n[33])
n[50] = n[22]:choose(n[46], n[39])
n[51] = P:case{{n[14], n[48]}, {n[33], n[49]}}
n[52] = (n[11] * 3)
n[53] = n[1]:not_()
n[54] = P:case{{n[37], n[52]}, default = n[4]}
n[55] = n[32]:coalesce(n[47], D0)
n[56] = q2:eq(J1)
out.o1 = n[56]
out.o2 = n[54]
out.o3 = n[55]
out.o4 = n[17]
return out
