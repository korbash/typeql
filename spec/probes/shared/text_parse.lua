local support = tq.use("probe_support")
local probes = tq.namespace("text_parse_probes")

function probes.build(ns, storage, promised)
  local base = support.build(ns, storage)
  local function text(target)
    return promised and tq.String(target) or tq.String
  end
  local rows = {
    {ID=1, ACTIVE=true, GRP=1, B="true", N="12.5", D="2026-07-14", T="12:34:56", S="2026-07-14T01:02:03+00:00"},
    {ID=3, ACTIVE=false, GRP=1, B="no", N="0", D="2026-07-15", T="00:00:00", S="2026-07-15T00:00:00+00:00"},
  }
  if not promised then
    rows[#rows+1] = {ID=2, ACTIVE=true, GRP=1, B="12.5", N="bad", D="bad", T="bad", S="bad"}
    rows[#rows+1] = {ID=4, ACTIVE=true, GRP=2, B="bad", N="bad", D="bad", T="bad", S="bad"}
  end
  local E, e = base("Event", tq.Integer, {
    active=tq.Bool, grp=tq.Integer, b=text(tq.Bool), n=text(tq.Number),
    d=text(tq.Date), t=text(tq.TimeOfDay), s=text(tq.Time),
  }, rows)
  return E, e, {
    boolean = e.b:to_boolean(), number = e.n:to_number(), day = e.d:to_date(),
    clock = e.t:to_time(), instant = e.s:to_datetime(),
  }
end
