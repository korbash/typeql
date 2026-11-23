local null = require('typeql.json').null
local columns = {
  {name='id',kind='number'}, {name='base',kind='string'}, {name='actor_id',kind='number'},
  {name='year',kind='number'}, {name='stamp',kind='datetime'}, {name='email',kind='string'}, {name='amount',kind='number'},
}
return function(empty)
  return {
    normalize_dates=false,
    tables={{database='fixture',name='decoder_orders',fields=columns,rows=empty and {} or {
      {id=1,base='user',actor_id=42,year=2024,stamp='2024-01-01T12:00:00Z',email='42',amount=42},
      {id=2,base='bot',actor_id=42,year=2024,email='42',amount=42},
      {id=3,base='user',actor_id=42,year=2024,email='43',amount=0.125},
    }}},
    queries=empty and {
      {selector='sql.decoded_union.year_cube',expected={{year='all',orders=null}}},
      {selector='sql.decoded_union.year_cube_axes',expected={{year='all'}}},
    } or {
      {selector='sql.decoded_union.buyers',expected={{label=42},{label=42}}},
      {selector='sql.decoded_union.counts',expected={{orders=2},{orders=1}}},
      {selector='sql.decoded_union.unique',expected={{buyers=2}}},
      {selector='sql.decoded_union.products',expected={{products=3}}},
      {selector='sql.decoded_union.product_roles',expected={{products=6}}},
      {selector='sql.decoded_union.ordered',expected={
        {id=1,buyer=42,is_bot=false,position=1},
        {id=2,buyer=42,is_bot=true,position=1},
        {id=3,buyer=42,is_bot=false,position=2},
      }},
      {selector='sql.decoded_union.mixed',expected={{label='42'},{label='42'},{label='43'},{label='0.125'}},shape={
        contains={'TO_VARIANT("u4"."value") AS "value"', 'UNION', 'TO_VARIANT("u6"."value") AS "value"'},
      }},
      {selector='sql.decoded_union.nullable_day',expected={{day='2024-01-01T00:00:00Z'},{day=null},{day=null}},shape={
        contains={' AS DATE)'},excludes={'TO_CHAR('},
      }},
      {selector='sql.decoded_union.year_cube',expected={{year='2024',orders=3},{year='all',orders=3}}},
      {selector='sql.decoded_union.mixed_fact_union',expected={{facts=3}},shape={
        contains={
          'TO_VARIANT("u4"."__typeql_fact_identity") AS "__typeql_fact_identity"',
          'TO_VARIANT("u8"."__typeql_fact_identity") AS "__typeql_fact_identity"',
        },
      }},
      {selector='sql.decoded_union.mixed_fact_case',expected={{facts=3}},shape={
        contains={'THEN TO_VARIANT("q7"."metric_', 'ELSE TO_VARIANT("q7"."metric_', '_fact_key")', 'COUNT(DISTINCT'},
      }},
      {selector='sql.decoded_union.canonical_amount',expected={
        {amount='all'}, {amount='42'}, {amount='0.125'},
      },shape={
        contains={"WHEN 'DECIMAL' THEN", "WHEN TO_DOUBLE('NaN') THEN 'NaN'",
          "WHEN TO_DOUBLE('inf') THEN 'inf'", "WHEN TO_DOUBLE('-inf') THEN '-inf'", 'RTRIM('},
      }},
      {selector='sql.decoded_union.canonical_ratio',expected={
        {ratio='summary',tenth='0.1'}, {ratio='21',tenth='other'}, {ratio='0.0625',tenth='other'},
      },shape={
        contains={"WHEN 'DECIMAL' THEN", ' / ', 'RTRIM(', "'TME'"},
      }},
      {selector='sql.decoded_union.unit_equality',expected={
        {id=1,rolled=true}, {id=2,rolled=false}, {id=3,rolled=false},
      }},
      {selector='sql.decoded_union.mixed_display',expected={
        {label='primary',plain='primary'}, {label='1.5',plain='1.5'}, {label='2.5',plain=null},
      }},
    },
  }
end
