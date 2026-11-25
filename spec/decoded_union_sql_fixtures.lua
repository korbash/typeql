local null = require('typeql.json').null
local columns = {
  {name='id',kind='number'}, {name='base',kind='string'}, {name='actor_id',kind='number'},
  {name='year',kind='number'}, {name='stamp',kind='datetime'}, {name='email',kind='string'}, {name='amount',kind='number'},
  {name='booked',kind='any'}, {name='fixed',kind='any'},
}
local function scalar(kind, text)
  return {__snowflake_scalar=kind, text=text}
end
return function(empty)
  return {
    normalize_dates=false,
    tables={{database='fixture',name='decoder_orders',fields=columns,rows=empty and {} or {
      {id=1,base='user',actor_id=42,year=2024,stamp='2024-01-01T12:00:00Z',email='42',amount=42,
        booked=scalar('TIMESTAMP_TZ','2024-01-01T00:00:00Z'),fixed=scalar('INTEGER','42.00')},
      {id=2,base='bot',actor_id=42,year=2024,email='42',amount=42,
        fixed=scalar('DECIMAL','-1.2345678901234567890123456789012345678E29')},
      {id=3,base='user',actor_id=42,year=2024,email='43',amount=0.125,
        fixed=scalar('DECIMAL','1.2500e-22')},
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
        contains={'TO_VARIANT("u5"."value") AS "value"', 'UNION', 'TO_VARIANT("u7"."value") AS "value"'},
      }},
      {selector='sql.decoded_union.nullable_day',expected={{day='2024-01-01T00:00:00Z'},{day=null},{day=null}},shape={
        contains={' AS DATE)'},excludes={'TO_CHAR('},
      }},
      {selector='sql.decoded_union.mixed_day_union',expected={
        {label='2024-01-01'}, {label='42'}, {label='43'},
      },shape={
        contains={"'YYYY-MM-DD'"},excludes={"'YYYY-MM-DD\"T\"HH24:MI:SS.FF9TZH:TZM'"},
      }},
      {selector='sql.decoded_union.mixed_day_display',expected={
        {label='2024-01-01'}, {label='n/a'}, {label='n/a'},
      },shape={
        contains={"'YYYY-MM-DD'"},excludes={"'YYYY-MM-DD\"T\"HH24:MI:SS.FF9TZH:TZM'"},
      }},
      {selector='sql.decoded_union.fixed_decimal_text',expected={
        {plain='42',mixed='42'},
        {plain='-123456789012345678901234567890.12345678',mixed='-123456789012345678901234567890.12345678'},
        {plain='0.000000000000000000000125',mixed='0.000000000000000000000125'},
      }},
      {selector='sql.decoded_union.year_cube',expected={{year='2024',orders=3},{year='all',orders=3}}},
      {selector='sql.decoded_union.mixed_fact_union',expected={{facts=3}},shape={
        contains={
          'TO_VARIANT("u5"."__typeql_fact_identity") AS "__typeql_fact_identity"',
          'TO_VARIANT("u9"."__typeql_fact_identity") AS "__typeql_fact_identity"',
        },
      }},
      {selector='sql.decoded_union.mixed_fact_case',expected={{facts=3}},shape={
        contains={'THEN TO_VARIANT(CASE WHEN', 'ELSE TO_VARIANT("b3"."amount") END AS "__typeql_row_2"', 'THEN ARRAY_CONSTRUCT(', 'COUNT(DISTINCT "q2"."__typeql_row_2")'},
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
        contains={"WHEN 'INTEGER' THEN", "WHEN 'DECIMAL' THEN", ' / ', 'RTRIM(', "'TME'"},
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
