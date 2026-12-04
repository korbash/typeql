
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
n[1] = P:case{{p.c, p.b}, {p.c, p.c}}
n[2] = p.x:gt(0)
n[3] = q2:to_month()
n[4] = p.c:choose(n[2], n[2])
n[5] = q2:eq(J1)
n[6] = p.y:gt(2)
n[7] = (p.y - p.y)
n[8] = p.e:coalesce(n[5])
n[9] = n[7]:coalesce(n[7], 0)
n[10] = n[3]:coalesce(n[3], D0)
n[11] = P:case{{n[8], p.x}, default = n[9]}
n[12] = n[8]:choose(n[10], n[10])
n[13] = P:case{{n[6], n[11]}, default = p.y}
n[14] = n[13]:coalesce(n[9], 0)
n[15] = n[10]:coalesce(q, D0)
n[16] = n[14]:eq(n[9])
n[17] = n[10]:to_month()
n[18] = n[16]:choose(p.b, n[6])
n[19] = n[7]:coalesce(n[14], 0)
n[20] = P:case{{p.b, n[7]}, default = n[19]}
n[21] = P:case{{n[6], n[16]}, {n[4], n[8]}, default = n[16]}
n[22] = n[13]:coalesce(n[9], 0)
n[23] = (n[22] - 1)
n[24] = (n[9] + 2)
n[25] = n[17]:coalesce(n[17], D0)
n[26] = n[18]:eq(n[16])
n[27] = n[23]:eq(n[24])
n[28] = n[19]:eq(n[19])
n[29] = n[19]:gt(1)
n[30] = n[13]:eq(n[19])
n[31] = n[9]:gt(2)
n[32] = n[30]:choose(n[17], n[25])
n[33] = n[30]:or_(n[2])
n[34] = n[24]:eq(n[24])
n[35] = q2:coalesce(n[17], D0)
n[36] = n[30]:or_(n[34])
n[37] = n[31]:coalesce(n[30])
n[38] = p.x:gt(0)
n[39] = (n[24] * 3)
n[40] = n[38]:choose(n[15], n[32])
n[41] = n[39]:eq(n[9])
n[42] = P:case{{n[41], n[23]}, default = n[39]}
n[43] = P:case{{n[37], n[10]}, {n[38], n[15]}}
n[44] = n[14]:coalesce(n[24], 0)
n[45] = (n[22] * 2)
n[46] = P:case{{n[21], n[44]}, default = n[42]}
n[47] = P:case{{n[6], n[24]}, default = n[46]}
n[48] = n[47]:eq(n[47])
n[49] = n[22]:eq(n[45])
n[50] = n[49]:choose(n[49], n[38])
n[51] = n[43]:to_month()
n[52] = n[50]:choose(n[49], n[41])
n[53] = P:case{{n[50], q}, {n[50], n[40]}}
n[54] = n[49]:not_()
n[55] = n[47]:eq(n[46])
n[56] = n[49]:choose(n[48], n[29])
n[57] = P:case{{p.b, n[53]}, {n[56], n[53]}}
n[58] = n[50]:coalesce(n[56])
n[59] = n[58]:or_(n[58])
n[60] = n[35]:coalesce(n[43], D0)
n[61] = n[59]:coalesce(n[52])
n[62] = n[61]:choose(n[60], q2)
n[63] = (n[39] + 1)
n[64] = n[15]:coalesce(n[10], D0)
out.o1 = n[61]
out.o2 = n[63]
out.o3 = n[64]
out.o4 = n[36]
return out
