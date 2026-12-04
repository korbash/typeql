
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
  {ID = 10, B = F, C = T, E = T, X = 2, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = 3},
  {ID = 11, B = F, C = T, E = F, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03"},
  {ID = 12, B = F, C = T, X = 3, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = -2},
  {ID = 13, B = F, C = F, E = T, X = 4, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 5},
  {ID = 14, B = F, C = F, E = F, X = 0, G = 3, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05", Y = 0},
  {ID = 15, B = F, C = F, X = 5, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = 3},
  {ID = 16, B = F, E = T, Z = 0, G = 2, K = 9, K2 = 2, D = "2026-01-02"},
  {ID = 17, B = F, E = F, X = 7, Z = 2, D = "2026-01-05", D2 = "2026-01-03", Y = -2},
  {ID = 18, B = F, X = 1, G = 1, K = 1, K2 = 1, D = "2026-01-01", D2 = "2026-01-02", Y = 5},
  {ID = 19, C = T, E = T, X = 2, Z = 1, G = 2, K = 2, K2 = 3, D = "2026-01-02", D2 = "2026-01-01", Y = 0},
  {ID = 20, C = T, E = F, Z = 0, K = 3, K2 = 2, D = "2026-01-03", D2 = "2026-01-05", Y = 3},
  {ID = 21, C = T, X = 3, Z = 2, G = 3, K = 4, D2 = "2026-01-02"},
  {ID = 22, C = F, E = T, X = 4, G = 2, K = 9, K2 = 1, D = "2026-01-02", Y = -2},
  {ID = 23, C = F, E = F, X = 0, Z = 1, K2 = 3, D = "2026-01-05", D2 = "2026-01-03", Y = 5},
  {ID = 24, C = F, X = 5, Z = 0, G = 1, K = 1, K2 = 2, D = "2026-01-01", D2 = "2026-01-02", Y = 0},
  {ID = 25, E = T, Z = 2, G = 2, K = 2, D = "2026-01-02", D2 = "2026-01-01", Y = 3},
  {ID = 26, E = F, X = 7, K = 3, K2 = 1, D = "2026-01-03", D2 = "2026-01-05"},
  {ID = 27, X = 1, Z = 1, G = 1, K = 4, K2 = 3, D2 = "2026-01-02", Y = -2}})
local p, P, out, day = m.p, m.P, m.out, m.day
local n = {}
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
n[1] = P:case{{p.b:eq(p.c), p.b:not_()}, default = p.b}
n[2] = n[1]:and_(p.e):or_(n[1]:not_():and_(p.e:not_()))
n[3] = P:case{{n[2]:eq(p.b), n[2]:not_()}, default = n[2]}
n[4] = n[3]:and_(p.c):or_(n[3]:not_():and_(p.c:not_()))
n[5] = P:case{{n[4]:eq(p.e), n[4]:not_()}, default = n[4]}
n[6] = n[5]:and_(p.b):or_(n[5]:not_():and_(p.b:not_()))
n[7] = P:case{{n[6]:eq(p.c), n[6]:not_()}, default = n[6]}
n[8] = n[7]:and_(p.e):or_(n[7]:not_():and_(p.e:not_()))
n[9] = P:case{{n[8]:eq(p.b), n[8]:not_()}, default = n[8]}
n[10] = n[9]:and_(p.c):or_(n[9]:not_():and_(p.c:not_()))
n[11] = P:case{{n[10]:eq(p.e), n[10]:not_()}, default = n[10]}
n[12] = n[11]:and_(p.b):or_(n[11]:not_():and_(p.b:not_()))
n[13] = P:case{{n[12]:eq(p.c), n[12]:not_()}, default = n[12]}
n[14] = n[13]:and_(p.e):or_(n[13]:not_():and_(p.e:not_()))
n[15] = P:case{{n[14]:eq(p.b), n[14]:not_()}, default = n[14]}
n[16] = n[15]:and_(p.c):or_(n[15]:not_():and_(p.c:not_()))
n[17] = P:case{{n[16]:eq(p.e), n[16]:not_()}, default = n[16]}
n[18] = n[17]:and_(p.b):or_(n[17]:not_():and_(p.b:not_()))
n[19] = P:case{{n[18]:eq(p.c), n[18]:not_()}, default = n[18]}
n[20] = n[19]:and_(p.e):or_(n[19]:not_():and_(p.e:not_()))
n[21] = P:case{{n[20]:eq(p.b), n[20]:not_()}, default = n[20]}
n[22] = n[21]:and_(p.c):or_(n[21]:not_():and_(p.c:not_()))
n[23] = P:case{{n[22]:eq(p.e), n[22]:not_()}, default = n[22]}
n[24] = n[23]:and_(p.b):or_(n[23]:not_():and_(p.b:not_()))
n[25] = P:case{{n[24]:eq(p.c), n[24]:not_()}, default = n[24]}
n[26] = n[25]:and_(p.e):or_(n[25]:not_():and_(p.e:not_()))
n[27] = P:case{{n[26]:eq(p.b), n[26]:not_()}, default = n[26]}
n[28] = n[27]:and_(p.c):or_(n[27]:not_():and_(p.c:not_()))
n[29] = P:case{{n[28]:eq(p.e), n[28]:not_()}, default = n[28]}
n[30] = n[29]:and_(p.b):or_(n[29]:not_():and_(p.b:not_()))
n[31] = P:case{{n[30]:eq(p.c), n[30]:not_()}, default = n[30]}
n[32] = n[31]:and_(p.e):or_(n[31]:not_():and_(p.e:not_()))
out.v = n[32]
return out
