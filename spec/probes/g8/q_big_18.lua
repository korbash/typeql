
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = q2:to_month()
n[2] = p.b:or_(p.c)
n[3] = (p.x * 3)
n[4] = n[2]:coalesce(p.b)
n[5] = n[3]:coalesce(n[3], 0)
n[6] = P:case{{n[2], p.x}, default = p.x}
n[7] = (n[5] * 3)
n[8] = p.e:choose(q2, q2)
n[9] = n[5]:gt(0)
n[10] = P:case{{n[9], q2}, {p.e, n[1]}}
n[11] = p.c:and_(p.b)
n[12] = P:case{{n[4], n[8]}, {p.b, n[10]}}
n[13] = n[11]:coalesce(n[11])
n[14] = n[4]:choose(n[12], n[1])
n[15] = n[2]:choose(n[7], p.y)
n[16] = (p.y - 3)
n[17] = (n[16] + 3)
n[18] = (n[17] - p.x)
n[19] = (n[18] + 2)
n[20] = n[13]:coalesce(n[4])
n[21] = n[13]:choose(q, n[8])
n[22] = n[20]:choose(n[14], n[8])
n[23] = n[7]:coalesce(n[19], 0)
n[24] = P:case{{n[9], n[15]}, default = n[18]}
n[25] = q:eq(J2)
n[26] = P:case{{n[9], n[1]}, {n[25], n[21]}}
n[27] = P:case{{n[25], n[12]}, {n[25], n[26]}}
n[28] = n[9]:coalesce(n[25])
n[29] = n[24]:coalesce(n[23], 0)
n[30] = p.c:or_(n[4])
n[31] = P:case{{p.e, n[23]}, default = n[29]}
n[32] = n[31]:eq(n[31])
n[33] = n[13]:eq(n[32])
n[34] = (n[24] - 2)
n[35] = n[10]:coalesce(n[27], D0)
n[36] = n[31]:eq(n[5])
n[37] = P:case{{p.b, n[35]}, {n[28], n[26]}}
n[38] = n[8]:coalesce(n[27], D0)
n[39] = n[32]:eq(p.e)
n[40] = P:case{{n[39], n[38]}, {n[39], n[38]}}
n[41] = n[40]:coalesce(n[35], D0)
n[42] = n[13]:coalesce(n[32])
n[43] = n[36]:choose(n[39], n[42])
n[44] = P:case{{n[42], n[23]}, default = n[3]}
n[45] = n[43]:and_(n[39])
n[46] = n[2]:not_()
n[47] = n[38]:coalesce(n[41], D0)
n[48] = n[28]:choose(n[45], n[11])
n[49] = q2:coalesce(n[47], D0)
n[50] = n[49]:eq(J2)
n[51] = P:case{{n[45], n[50]}, {n[42], n[48]}, default = n[46]}
n[52] = n[49]:coalesce(n[41], D0)
n[53] = n[3]:gt(3)
n[54] = P:case{{p.c, n[52]}, {n[46], n[49]}}
n[55] = P:case{{n[51], p.c}, {n[50], n[53]}}
n[56] = n[40]:coalesce(q2, D0)
out.o1 = n[55]
out.o2 = n[44]
out.o3 = n[56]
out.o4 = n[28]
return out
