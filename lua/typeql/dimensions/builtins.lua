-- Public built-in sets. These declarations also feed type analysis and LSP.
local M = {}
function M.define(S)
  S.String=S.builtin('String',{primitive='string'},S.text_parse)
  S.Number=S.builtin('Number',{primitive='number'})
  S.Integer=S.refine('Integer',S.Number,{predicate='integer'})
  S.NonZeroNumber=S.refine('NonZeroNumber',S.Number,{predicate='nonzero'})

  -- The remaining primitive scalar sets have no parameterized form.
  S.Bool=S.builtin('Bool',{primitive='boolean'})
  S.Null=S.builtin('Null',{primitive='null'})
  S.Unit=S.builtin('Unit',{primitive='unit'})

  S.True=S.literal(true,S.Bool); S.False=S.literal(false,S.Bool)

  -- UTC boundaries: coarser alignment means a smaller set of timestamps.
  -- Week and Month overlap; neither contains the other.
  S.Time=S.builtin('Time',{primitive='datetime'})
  S.DateTime=S.alias(S.Time,'DateTime')
  local function instant(name,parent,unit,step)
    S[name]=S.refine(name,parent,{temporal='instant',unit=unit,step=step})
  end
  instant('Second',S.Time,'second',1)
  instant('Minute',S.Second,'minute',60)
  instant('Hour',S.Minute,'hour',3600)
  instant('Day',S.Hour,'day',86400)
  S.Date=S.alias(S.Day,'Date')
  instant('Week',S.Day,'week',604800)
  instant('Month',S.Day,'month')
  instant('Quarter',S.Month,'quarter')
  instant('Year',S.Quarter,'year')
  S.TimeOfDay=S.builtin('TimeOfDay',{primitive='time'})

  -- Fixed durations are represented as seconds, calendar durations as months.
  S.Duration=S.builtin('Duration',{primitive='duration'})
  local parent=S.Duration
  for _,item in ipairs{{'Seconds',1},{'Minutes',60},{'Hours',3600},{'Days',86400},{'Weeks',604800}} do
    local step=item[2]
    S[item[1]]=S.refine(item[1],parent,{temporal='duration',step=step})
    parent=S[item[1]]
  end
  S.CalendarDuration=S.builtin('CalendarDuration',{primitive='calendar_duration'})
  parent=S.CalendarDuration
  for _,item in ipairs{{'Months',1},{'Quarters',3},{'Years',12}} do
    local step=item[2]
    S[item[1]]=S.refine(item[1],parent,{temporal='calendar',step=step})
    parent=S[item[1]]
  end
  S.Record=S.builtin('Record')
end
return M
