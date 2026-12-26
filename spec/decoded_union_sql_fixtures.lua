local null = require('typeql.json').null
local columns = {
  {name='id',kind='integer'}, {name='base',kind='string'}, {name='actor_id',kind='integer'},
  {name='year',kind='integer'}, {name='stamp',kind='datetime'}, {name='email',kind='string'}, {name='amount',kind='number'},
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
        {identifier=1,buyer=42,is_bot=false,position=1},
        {identifier=2,buyer=42,is_bot=true,position=1},
        {identifier=3,buyer=42,is_bot=false,position=2},
      }},
      {selector='sql.decoded_union.mixed',expected={{label='42'},{label='42'},{label='43'},{label='0.125'}},shape={
        metrics={array_values=0, unions=0, union_alls=1, type_checks=0},
      }},
      {selector='sql.decoded_union.nullable_day',expected={{day='2024-01-01'},{day=null},{day=null}},shape={
        structure={["cast:DATE"]={min=1},["function:TO_CHAR"]=0},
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
      {selector='sql.decoded_union.fixed_decimal_text',native_numeric_text_columns={'plain','mixed'},expected={
        {plain='42',mixed='42'},
        {plain='-123456789012345678901234567890.12345678',mixed='-123456789012345678901234567890.12345678'},
        {plain='0.000000000000000000000125',mixed='0.000000000000000000000125'},
      }},
      {selector='sql.decoded_union.year_cube',expected={{year='2024',orders=3},{year='all',orders=3}}},
      {selector='sql.decoded_union.mixed_fact_union',expected={{facts=3}},shape={
        structure={["set:union_all"]={min=1},["function:ARRAY_CONSTRUCT"]=0,["function:TO_VARIANT"]=0},
      }},
      {selector='sql.decoded_union.mixed_fact_case',expected={{facts=3}},shape={
        structure={["function:COUNT_DISTINCT"]={min=1},["predicate:is_null"]={min=1},["function:COALESCE"]={min=1},["function:ARRAY_CONSTRUCT"]=0},
      }},
      {selector='sql.decoded_union.canonical_amount',expected={
        {amount='all'}, {amount='42'}, {amount='0.125'},
      },shape={
        structure={["function:TO_VARCHAR"]={min=1},["function:RTRIM"]=0,["function:ARRAY_CONSTRUCT"]=0,["function:TYPEOF"]=0},
      }},
      {selector='sql.decoded_union.canonical_ratio',native_numeric_text_columns={'ratio','tenth'},expected={
        {ratio='summary',tenth='0.1'}, {ratio='21',tenth='other'}, {ratio='0.0625',tenth='other'},
      },shape={
        structure={["operator:/"]={min=1},["function:TO_VARCHAR"]={min=1},["function:RTRIM"]=0,["function:ARRAY_CONSTRUCT"]=0,["function:TYPEOF"]=0},
      }},
      {selector='sql.decoded_union.unit_equality',expected={
        {identifier=1,rolled=true}, {identifier=2,rolled=false}, {identifier=3,rolled=false},
      }},
      {selector='sql.decoded_union.mixed_display',expected={
        {label='primary',plain='primary'}, {label='1.5',plain='1.5'}, {label='2.5',plain=null},
      }},
    },
  }
end
