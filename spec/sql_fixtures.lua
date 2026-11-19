local null = require('typeql.json').null
local day = '2026-01-01T12:00:00Z'
local next_day = '2026-01-02T12:00:00Z'

local function query(name, expected)
  return {selector='sql.sample.' .. name, expected=expected}
end
local function table_seed(name, columns, rows)
  local fields = {}
  for _, field in ipairs(columns) do fields[#fields + 1] = {name=field, kind='any'} end
  return {database='fixture', name=name, fields=fields, rows=rows}
end
local function reading(row_key, id, sensor, value, at)
  return {row_key=row_key, id=id, sensor=sensor, value=value, at=at}
end
local function joined(id, sensor, label, region, value)
  return {id=id,sensor=sensor,label=label,region=region,value=value}
end
local function pullback(id, sensor, total, ratio)
  return {id=id,sensor=sensor,total_value=total,relative_value=ratio}
end

return {
  normalize_dates=false,
  bindings={minimum=10, sensors={'s1','s2'}, score_offset=10},
  tables={
    table_seed('sites',{'site_key','region'},{{site_key='north',region='A'},{site_key='south',region='B'}}),
    table_seed('sensors',{'sensor_key','site','label','score','ingestion'},{
      {sensor_key='s1',site='north',label='Sensor one',score=1,ingestion='unused'},
      {sensor_key='s2',site='south',label='Sensor two',score=3},
      {sensor_key='s3'},
    }),
    table_seed('readings',{'row_key','id','sensor','value','at'},{
      reading(1,1,'s1',10,day), reading(2,1,'s1',10,'2026-01-01T17:30:00Z'), reading(3,2,'s1',20,next_day),
      reading(4,3,'s2',7,day), reading(5,4,'s3',3,day), reading(6,5,nil,5,day),
    }),
  },
  queries={
    query('join',{
      joined(1,'s1','Sensor one','A',10), joined(1,'s1','Sensor one','A',10),
      joined(2,'s1','Sensor one','A',20), joined(3,'s2','Sensor two','B',7),
      joined(4,'s3',null,null,3), joined(5,null,null,null,5),
    }),
    query('same_table',{{id='s1',label='Sensor one'},{id='s2',label='Sensor two'},{id='s3',label=null}}),
    query('reverse_parameter',{
      {id=1,score=11},{id=1,score=11},{id=2,score=11},{id=3,score=13},{id=4,score=null},{id=5,score=null},
    }),
    query('pullback',{
      pullback(1,'s1',40,0.75), pullback(1,'s1',40,0.75), pullback(2,'s1',40,1.5),
      pullback(3,'s2',7,1), pullback(4,'s3',3,1), pullback(5,null,null,null),
    }),
    query('shared_union',{{value=3}}),
    query('count',{{value=6}}),
    query('empty',{{value=null}}),
    query('flags',{{enabled=false},{enabled=true},{enabled=null}}),
    query('parameter',{{value=3}}),
    query('sensors',{{value=4}}),
    query('previous_calendar_day',{
      {id=1,previous=null},{id=1,previous=null},{id=2,previous=20},
      {id=3,previous=null},{id=4,previous=null},{id=5,previous=null},
    }),
    query('cube',{
      {site='north',level='["site"]',value=40,__typeql_axis_1='"north"',__typeql_grouping_1=0},
      {site='south',level='["site"]',value=7,__typeql_axis_1='"south"',__typeql_grouping_1=0},
      {site=null,level='[]',value=47,__typeql_axis_1=null,__typeql_grouping_1=1},
    }),
  },
}
