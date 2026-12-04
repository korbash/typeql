
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "bad", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D = "bad", D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "bad", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D = "bad", D2 = "2026-01-02"},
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
n[1] = p.e:not_()
n[2] = n[1]:and_(p.e)
n[3] = P:case{{p.c, n[2]}, {n[1], p.c}, default = n[2]}
n[4] = P:case{{n[2], p.y}, default = p.y}
n[5] = p.b:or_(n[3])
n[6] = P:case{{n[2], q}, {n[1], q}}
n[7] = n[1]:eq(n[1])
n[8] = q2:to_month()
n[9] = p.x:coalesce(p.y, 0)
n[10] = (n[9] + n[9])
n[11] = n[9]:gt(-1)
n[12] = p.x:eq(n[10])
n[13] = (n[10] + n[10])
n[14] = n[5]:coalesce(n[3])
n[15] = n[13]:eq(n[4])
n[16] = n[6]:coalesce(n[6], D0)
n[17] = n[15]:coalesce(n[15])
n[18] = P:case{{n[17], n[16]}, {n[14], q}}
n[19] = (n[10] * 2)
n[20] = n[19]:coalesce(n[19], 0)
n[21] = P:case{{n[15], q2}, {n[14], n[18]}}
n[22] = n[4]:coalesce(n[13], 0)
n[23] = p.b:eq(n[15])
n[24] = n[17]:choose(n[22], n[9])
n[25] = P:case{{n[15], n[12]}, {n[23], n[23]}, default = n[23]}
n[26] = n[5]:choose(n[15], n[25])
n[27] = (n[22] * 3)
n[28] = n[26]:choose(n[20], n[24])
n[29] = (n[4] + n[27])
n[30] = n[23]:eq(n[23])
n[31] = q2:to_month()
n[32] = n[31]:coalesce(q2, D0)
n[33] = (n[28] + 1)
n[34] = p.b:coalesce(n[25])
n[35] = n[34]:coalesce(n[30])
n[36] = n[26]:choose(n[27], n[27])
n[37] = (n[36] * 3)
n[38] = n[32]:eq(J2)
n[39] = n[30]:not_()
n[40] = P:case{{n[26], n[37]}, default = n[27]}
n[41] = (n[40] * 2)
n[42] = n[11]:choose(n[40], n[41])
n[43] = n[41]:gt(-2)
n[44] = (n[36] * 3)
n[45] = P:case{{n[43], n[16]}, {n[35], n[32]}}
n[46] = n[44]:eq(n[44])
n[47] = n[46]:or_(n[43])
n[48] = (n[42] + 1)
n[49] = n[39]:and_(n[35])
n[50] = n[10]:eq(n[48])
n[51] = n[50]:coalesce(n[50])
n[52] = n[44]:eq(n[40])
n[53] = P:case{{n[52], n[48]}, default = n[44]}
n[54] = n[45]:eq(J2)
n[55] = (n[53] + n[53])
n[56] = P:case{{n[54], n[52]}, {n[54], n[49]}, default = n[51]}
n[57] = n[22]:eq(n[42])
n[58] = n[49]:and_(n[54])
n[59] = n[48]:gt(2)
n[60] = n[59]:not_()
n[61] = (p.x - n[53])
n[62] = n[16]:coalesce(n[45], D0)
n[63] = n[35]:choose(n[61], n[55])
n[64] = n[32]:coalesce(n[18], D0)
out.o1 = n[60]
out.o2 = n[63]
out.o3 = n[64]
out.o4 = n[50]
return out
