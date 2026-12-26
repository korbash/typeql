
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "2026-01-02", Y = 0},
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "bad", D2 = "bad", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "bad", D2 = "bad"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "bad", D2 = "bad", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "bad", D2 = "bad", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D = "bad", D2 = "bad", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "bad", D2 = "bad"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "bad", D2 = "bad", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "bad", D2 = "bad", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "bad", D2 = "bad", Y = 0},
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
n[1] = p.c:choose(p.x, p.y)
n[2] = p.x:eq(p.y)
n[3] = P:case{{p.b, q}}:max{by = p.g}:at(p.g)
n[4] = n[2]:coalesce(p.e)
n[5] = p.e:choose(p.c, n[4])
n[6] = n[4]:and_(p.c)
n[7] = n[6]:coalesce(n[4])
n[8] = p.e:eq(n[6])
n[9] = n[1]:coalesce(p.y, 0)
n[10] = n[3]:coalesce(q, D0)
n[11] = n[8]:eq(n[4])
n[12] = (p.x * 2)
n[13] = (n[12] * 3)
n[14] = p.x:eq(n[13])
n[15] = P:case{{p.e, q2}, {n[5], n[10]}}
n[16] = n[9]:lag{order_by = p.id.key[1]}
n[17] = n[2]:not_()
n[18] = n[7]:or_(p.b)
n[19] = P:case{{n[18], n[13]}, default = p.y}
n[20] = n[8]:choose(n[11], n[6])
n[21] = n[3]:to_month()
n[22] = (n[19] - 1)
n[23] = n[11]:choose(n[22], n[19])
n[24] = n[21]:eq(J1)
n[25] = n[9]:coalesce(n[16], 0)
n[26] = n[24]:or_(n[18])
n[27] = n[26]:coalesce(p.c)
n[28] = n[24]:not_()
n[29] = n[11]:coalesce(p.c)
n[30] = n[28]:or_(n[24])
n[31] = n[29]:choose(n[7], n[8])
n[32] = n[31]:eq(n[29])
n[33] = n[32]:eq(n[29])
n[34] = n[30]:coalesce(n[29])
n[35] = n[28]:or_(n[33])
n[36] = (n[12] - n[1])
n[37] = q2:coalesce(n[3], D0)
n[38] = n[37]:to_month()
n[39] = n[35]:choose(n[26], p.e)
n[40] = n[35]:or_(n[39])
n[41] = n[35]:choose(n[10], n[15])
n[42] = n[40]:eq(n[32])
n[43] = P:case{{p.b, n[38]}}:max{by = p.g}:at(p.g)
n[44] = n[42]:coalesce(n[7])
out.o1 = n[44]
out.o2 = n[36]
out.o3 = n[43]
out.o4 = n[26]
return out
