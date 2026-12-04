
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 2, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "bad"},
  {ID = 2, B = T, C = T, E = F, K = 3, K2 = 1, D = "2026-01-03", D2 = "bad", Y = -2},
  {ID = 3, B = T, C = T, X = 3, Z = 1, G = 1, K = 4, K2 = 3, D2 = "bad", Y = 5},
  {ID = 4, B = T, C = F, E = T, X = 4, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02", Y = 0},
  {ID = 5, B = T, C = F, E = F, X = 0, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = 3},
  {ID = 6, B = T, C = F, X = 5, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, B = T, E = T, Z = 1, G = 3, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = -2},
  {ID = 8, B = T, E = F, X = 7, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 5},
  {ID = 9, B = T, X = 1, Z = 2, G = 1, K = 4, D2 = "bad", Y = 0},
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
n[1] = P:case{{p.b, q}}
n[2] = P:case{{n[1]:eq(J1), q2}, {p.c, n[1]}}:coalesce(P:case{{p.b, q:to_month()}})
n[3] = P:case{{n[2]:eq(J1), q2}, {p.c, n[2]}}:coalesce(P:case{{p.b, q:to_month()}})
n[4] = P:case{{n[3]:eq(J1), q2}, {p.c, n[3]}}:coalesce(P:case{{p.b, q:to_month()}})
n[5] = P:case{{n[4]:eq(J1), q2}, {p.c, n[4]}}:coalesce(P:case{{p.b, q:to_month()}})
n[6] = P:case{{n[5]:eq(J1), q2}, {p.c, n[5]}}:coalesce(P:case{{p.b, q:to_month()}})
n[7] = P:case{{n[6]:eq(J1), q2}, {p.c, n[6]}}:coalesce(P:case{{p.b, q:to_month()}})
n[8] = P:case{{n[7]:eq(J1), q2}, {p.c, n[7]}}:coalesce(P:case{{p.b, q:to_month()}})
n[9] = P:case{{n[8]:eq(J1), q2}, {p.c, n[8]}}:coalesce(P:case{{p.b, q:to_month()}})
n[10] = P:case{{n[9]:eq(J1), q2}, {p.c, n[9]}}:coalesce(P:case{{p.b, q:to_month()}})
n[11] = P:case{{n[10]:eq(J1), q2}, {p.c, n[10]}}:coalesce(P:case{{p.b, q:to_month()}})
n[12] = P:case{{n[11]:eq(J1), q2}, {p.c, n[11]}}:coalesce(P:case{{p.b, q:to_month()}})
n[13] = P:case{{n[12]:eq(J1), q2}, {p.c, n[12]}}:coalesce(P:case{{p.b, q:to_month()}})
n[14] = P:case{{n[13]:eq(J1), q2}, {p.c, n[13]}}:coalesce(P:case{{p.b, q:to_month()}})
n[15] = P:case{{n[14]:eq(J1), q2}, {p.c, n[14]}}:coalesce(P:case{{p.b, q:to_month()}})
n[16] = P:case{{n[15]:eq(J1), q2}, {p.c, n[15]}}:coalesce(P:case{{p.b, q:to_month()}})
n[17] = P:case{{n[16]:eq(J1), q2}, {p.c, n[16]}}:coalesce(P:case{{p.b, q:to_month()}})
out.v = n[17]
return out
