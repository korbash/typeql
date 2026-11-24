-- SQL shape checks previously made from Lua, with independent SQLite rows.
local null = require('typeql.json').null
local namespace = 'sql.compile_contracts'
local function seed(name, columns, rows)
  local fields = {}
  for _, column in ipairs(columns) do fields[#fields+1] = {name=column,kind='any'} end
  return {database='fixture',name=name,fields=fields,rows=rows}
end
local function query(name, view, expected, shape, options)
  return {selector=namespace..'.'..name,view=namespace..'.'..view,view_options=options,
    expected=expected,shape=shape}
end
local function failure(name, view, message)
  return {selector=namespace..'.'..name,view=namespace..'.'..view,expected_compile_error=message}
end
local roles = {}
for _, buyer in ipairs{'a@example.org','b@example.org'} do
  for _, seller in ipairs{'a@example.org','b@example.org'} do
    for _, enabled in ipairs{false,true} do
      roles[#roles+1] = {buyer_email=buyer,seller_email=seller,enabled_value=enabled}
    end
  end
end
local day, tomorrow = '2026-01-01T00:00:00Z', '2026-01-02T00:00:00Z'

return {
  project='spec/compile_models',
  groups={compile_contracts={
    normalize_dates=false,
    bindings={identity_salt=7},
    tables={
      seed('ordinary_names',{'id','name','kind','property'},{{id='x',name='ordinary',kind=2,property=false}}),
      seed('summary_source',{'id'},{{id='a'},{id='b'}}),
      seed('selected_source',{'id'},{{id='visible'}}),
      seed('cube_readings',{'id','day','country','sensor','amount'},{
        {id=1,day=day,country='DE',sensor='x',amount=5},
        {id=2,day=day,country='FR',sensor='x',amount=7},
        {id=3,day=tomorrow,country='FR',sensor='y',amount=9},
        {id=4,day=tomorrow,sensor='y'},
      }),
      seed('flat_products',{'id','enabled','label','amount','currency','optional_currency'},{
        {id=1,enabled=false,label='a',amount=3,currency='usd'},
        {id=2,enabled=true,label='b',amount=5,currency='eur',optional_currency='usd'},
      }),
      seed('join_users',{'id','email'},{{id='a',email='a@example.org'},{id='b',email='b@example.org'}}),
      seed('external_users',{'id'},{{id='HELLO'}}),
      seed('external_bots',{'id'},{{id='BOT'}}),
      seed('confirmed_users',{'id','confirmed'},{{id=1,confirmed=false},{id=2,confirmed=true},{id=3}}),
      seed('normalized_users',{'user_id','normalized'},{{user_id=1,normalized='alice@example.org'}}),
      seed('users_by_email',{'id','email'},{{id=1,email='alice@example.org'}}),
      seed('case_users',{'id','manager_id','name','active'},{
        {id=1,manager_id=2,name='Anna',active=true},
        {id=2,manager_id=3,name='Boris',active=false},
        {id=3,manager_id=3,name='Cora',active=true},
      }),
      seed('deals_by_email',{'deal_id','buyer_email'},{
        {deal_id=1,buyer_email='alice@example.org'},{deal_id=2,buyer_email='unknown@example.org'},{deal_id=3},
      }),
      seed('calendar_events',{'id','day','category','amount'},{
        {id=1,day=day,category='A',amount=5},{id=2,day=tomorrow,category='A',amount=7},
        {id=3,day='2026-02-01T00:00:00Z',category='A',amount=11},{id=4,day=day,category='B',amount=1},
      }),
      seed('constant_table',{'id','optional'},{{id=1,optional=7},{id=2}}),
      seed('raw_items',{'id'},{{id='first'},{id='other'}}),
      seed('runtime_named_storage',{'id','_runtime'},{{id='row',_runtime=3}}),
      seed('reverse_builder',{'public_id','amount_cents'},{{public_id='row',amount_cents=425}}),
    },
    queries={
      query('ordinary','ordinary_names',{{id='x',name='ordinary',kind=2,property=false}},{
        contains={'"PROPERTY"'},column_types={name={type='String'},kind={type='Number'},property={type='Bool'}},
      }),
      query('summary','summary_display',{{count=2}},{contains={'COUNT('}}),
      query('selected','selected_source',{{id='visible'}},{contains={'"ID"'},excludes={'"HIDDEN"'}},{{only={'id'}}}),
      failure('hidden','hidden_read','metric hidden has no explicitly selected physical binding'),
      query('subtotals','all_sites',{{sensors=2,repeat_sensors=1}},{contains={'UNION','GROUP BY','COUNT(1)'}}),
      query('product','display_product',{
        {amount=6,optional_amount=null,enabled=false,label='a'},{amount=10,optional_amount=5,enabled=true,label='b'},
      },{contains={'ARRAY_CONSTRUCT(','"OPTIONAL_CURRENCY"','"flat_products"'}}),
      query('roles','joined_roles',roles,{contains={'CROSS JOIN','AS "buyer_email"','AS "seller_email"'}}),
      failure('unbound','unbound','no explicitly selected physical implementation'),
      query('renamed','label_provider',{{labelled='hello',is_bot=false}},{contains={'LOWER(','AS "labelled"'}},
        {{only={'label','is_bot'}},{rename={label='labelled'}}}),
      query('aliases','membership_aliases',{{id='a'},{id='b'}},{contains={'WHERE'}},{{only={'id'}}}),
      query('classification','classification_outputs',{{tech='cv'},{tech='cv'},{tech='lite'}},{contains={"'cv'","'lite'",'UNION'}}),
      query('coalesced','classification_fallback',{{tech='cv'},{tech='lite'}},{contains={'COALESCE('}}),
      query('subset','subset_output',{{twice=30}},{contains={'WHERE',' > 10',' * 2'},columns={'twice'}},
        {{only={'double'}},{rename={double='twice'}}}),
      query('selected_union','subset_deals',{{id=1},{id=2}},{contains={'WHERE'}},{{only={'id'}}}),
      query('partitions','named_subset_outputs',{{double=10},{double=30}},{contains={' < 10',' >= 10','UNION'}}),
      query('navigation','actor_detail',{{title=null},{title='Interactive'},{title=null}},{
        contains={'__typeql_fact_identity','LEFT JOIN'},columns={'title'},
      }),
      query('finite_actor','finite_bot_kind',{{kind='interactive'},{kind='worker'}},{contains={'AS "kind"'}},{{rename={bot_type='kind'}}}),
      query('present','confirmed_users',{{id=1},{id=2}},{contains={'IS NOT NULL'},excludes={'= TRUE'}},{{only={'id'}}}),
      query('normalized','normalized_user',{{id=1,email='alice@example.org'}},{
        contains={'"USER_ID"','"NORMALIZED"'},excludes={'LOWER('},
      }),
      query('inverse','buyer_email_output',{{buyer=1},{buyer=null},{buyer=null}},{contains={'LEFT JOIN','"BUYER_EMAIL"','"EMAIL"'}}),
      query('temporal_literal','typed_literals',{{stamp='2026-06-01T00:00:00Z',equal=true}},{
        contains={"TO_TIMESTAMP_TZ('2026-06-01T00:00:00Z')"},
      }),
      query('manager_case','case_manager_rows',{
        {status='other',is_active=false,admin_name='Boris'},
        {status='active',is_active=true,admin_name=null},
      },{
        fields={['/sql']=[=[
WITH
"__typeql_1_read_78f159bd5402" AS (
  SELECT
    "read_78f159bd5402"."MANAGER_ID" AS "MANAGER_ID",
    "read_78f159bd5402"."ACTIVE" AS "ACTIVE"
  FROM "fixture"."case_users" AS "read_78f159bd5402"
  WHERE "read_78f159bd5402"."ID" IS NOT NULL
),

"__typeql_2_read_78f159bd5402" AS (
  SELECT
    "read_78f159bd5402"."ID" AS "ID",
    "read_78f159bd5402"."ACTIVE" AS "ACTIVE"
  FROM "fixture"."case_users" AS "read_78f159bd5402"
  WHERE "read_78f159bd5402"."ID" IS NOT NULL
),

"__typeql_3_bound_dimension" AS (
  SELECT
    "q1"."ACTIVE" AS "metric_58d6f7eb507ec0c8e7d1ae44efdf37755b70e705c35e8bdfe88f81ff8cb6cb49",
    "q1"."ID" AS "metric_ae44afe26bd1dc50b6c639288a3eb99246cd9ca4ab97fe3fcf38125d16b5a217"
  FROM "__typeql_2_read_78f159bd5402" AS "q1"
),

"__typeql_4_candidates" AS (
  SELECT
    CASE WHEN "q2"."metric_ae44afe26bd1dc50b6c639288a3eb99246cd9ca4ab97fe3fcf38125d16b5a217" IS NOT NULL THEN ARRAY_CONSTRUCT('base:81a84465636c6172656482a96e616d657370616365d92973716c2e636f6d70696c655f636f6e7472616374732e636173655f6d616e616765725f696e70757473a46e616d65a455736572', "q2"."metric_ae44afe26bd1dc50b6c639288a3eb99246cd9ca4ab97fe3fcf38125d16b5a217") END AS "__value"
  FROM "__typeql_3_bound_dimension" AS "q2"
  WHERE (NOT COALESCE(("q2"."metric_58d6f7eb507ec0c8e7d1ae44efdf37755b70e705c35e8bdfe88f81ff8cb6cb49" = TRUE), FALSE))
),

"__typeql_5_read_78f159bd5402" AS (
  SELECT
    "read_78f159bd5402"."ID" AS "ID"
  FROM "fixture"."case_users" AS "read_78f159bd5402"
  WHERE "read_78f159bd5402"."ID" IS NOT NULL
),

"__typeql_6_bound_dimension" AS (
  SELECT
    "q1"."ID" AS "metric_ae44afe26bd1dc50b6c639288a3eb99246cd9ca4ab97fe3fcf38125d16b5a217"
  FROM "__typeql_5_read_78f159bd5402" AS "q1"
),

"__typeql_7_inverse" AS (
  SELECT
    "q2"."metric_ae44afe26bd1dc50b6c639288a3eb99246cd9ca4ab97fe3fcf38125d16b5a217" AS "__key",
    CASE WHEN "q2"."metric_ae44afe26bd1dc50b6c639288a3eb99246cd9ca4ab97fe3fcf38125d16b5a217" IS NOT NULL THEN ARRAY_CONSTRUCT('base:81a84465636c6172656482a96e616d657370616365d92973716c2e636f6d70696c655f636f6e7472616374732e636173655f6d616e616765725f696e70757473a46e616d65a455736572', "q2"."metric_ae44afe26bd1dc50b6c639288a3eb99246cd9ca4ab97fe3fcf38125d16b5a217") END AS "__value"
  FROM "__typeql_6_bound_dimension" AS "q2"
),

"__typeql_8_inverse" AS (
  SELECT
    "q2"."metric_ae44afe26bd1dc50b6c639288a3eb99246cd9ca4ab97fe3fcf38125d16b5a217" AS "__key",
    "q2"."metric_ae44afe26bd1dc50b6c639288a3eb99246cd9ca4ab97fe3fcf38125d16b5a217" AS "__value"
  FROM "__typeql_6_bound_dimension" AS "q2"
),

"__typeql_9_candidates" AS (
  SELECT
    CASE WHEN "q2"."metric_ae44afe26bd1dc50b6c639288a3eb99246cd9ca4ab97fe3fcf38125d16b5a217" IS NOT NULL THEN ARRAY_CONSTRUCT('base:81a84465636c6172656482a96e616d657370616365d92973716c2e636f6d70696c655f636f6e7472616374732e636173655f6d616e616765725f696e70757473a46e616d65a455736572', "q2"."metric_ae44afe26bd1dc50b6c639288a3eb99246cd9ca4ab97fe3fcf38125d16b5a217") END AS "__value"
  FROM "__typeql_3_bound_dimension" AS "q2"
  WHERE "q2"."metric_58d6f7eb507ec0c8e7d1ae44efdf37755b70e705c35e8bdfe88f81ff8cb6cb49"
),

"__typeql_10_bound_dimension" AS (
  SELECT
    "q1"."ACTIVE" AS "metric_58d6f7eb507ec0c8e7d1ae44efdf37755b70e705c35e8bdfe88f81ff8cb6cb49",
    "q1"."MANAGER_ID" AS "metric_33d0917783568ae9347803956573de1ab162487d090aff3eb2f00ee19e94067a"
  FROM "__typeql_1_read_78f159bd5402" AS "q1"
),

"__typeql_11_read_78f159bd5402" AS (
  SELECT
    "read_78f159bd5402"."ID" AS "ID",
    "read_78f159bd5402"."NAME" AS "NAME"
  FROM "fixture"."case_users" AS "read_78f159bd5402"
  WHERE "read_78f159bd5402"."ID" IS NOT NULL
),

"__typeql_12_bound_dimension" AS (
  SELECT
    "q1"."ID" AS "metric_ae44afe26bd1dc50b6c639288a3eb99246cd9ca4ab97fe3fcf38125d16b5a217",
    "q1"."NAME" AS "metric_e9e4842ed551bb58d49bcf89184752cc91bfd48654f224367e318701eb678e0d"
  FROM "__typeql_11_read_78f159bd5402" AS "q1"
),

"__typeql_13_rows" AS (
  SELECT
    "f3"."metric_e9e4842ed551bb58d49bcf89184752cc91bfd48654f224367e318701eb678e0d" AS "metric_e9e4842ed551bb58d49bcf89184752cc91bfd48654f224367e318701eb678e0d",
    ARRAY_CONSTRUCT('base:81a84465636c6172656482a96e616d657370616365d92973716c2e636f6d70696c655f636f6e7472616374732e636173655f6d616e616765725f696e70757473a46e616d65a455736572', "f3"."metric_ae44afe26bd1dc50b6c639288a3eb99246cd9ca4ab97fe3fcf38125d16b5a217") AS "__typeql_fact_identity"
  FROM "__typeql_12_bound_dimension" AS "f3"
)

SELECT
  CASE WHEN COALESCE(("inverse_1"."__value" IN (SELECT "__value" FROM "__typeql_4_candidates")), FALSE) THEN CASE WHEN ("inverse_2"."__value" IS NOT NULL) THEN "bound_dimension_3"."metric_e9e4842ed551bb58d49bcf89184752cc91bfd48654f224367e318701eb678e0d" ELSE NULL END ELSE NULL END AS "admin_name",
  COALESCE((CASE WHEN COALESCE(("inverse_1"."__value" IN (SELECT "__value" FROM "__typeql_9_candidates")), FALSE) THEN 'active' ELSE 'other' END = 'active'), FALSE) AS "is_active",
  CASE WHEN COALESCE(("inverse_1"."__value" IN (SELECT "__value" FROM "__typeql_9_candidates")), FALSE) THEN 'active' ELSE 'other' END AS "status"
FROM "__typeql_10_bound_dimension" AS "q2"
LEFT JOIN "__typeql_7_inverse" AS "inverse_1" ON "q2"."metric_33d0917783568ae9347803956573de1ab162487d090aff3eb2f00ee19e94067a" = "inverse_1"."__key"
LEFT JOIN "__typeql_8_inverse" AS "inverse_2" ON "q2"."metric_33d0917783568ae9347803956573de1ab162487d090aff3eb2f00ee19e94067a" = "inverse_2"."__key"
LEFT JOIN "__typeql_13_rows" AS "bound_dimension_3" ON "inverse_1"."__value" = "bound_dimension_3"."__typeql_fact_identity"
WHERE "q2"."metric_58d6f7eb507ec0c8e7d1ae44efdf37755b70e705c35e8bdfe88f81ff8cb6cb49"]=]},
        column_types={status={type='"active" | "other"',nullable=false},is_active={type='Bool',nullable=false},
          admin_name={type='Null | String',nullable=true}},
      }),
      query('calendar','shifted_amount',{
        {previous=null,next_day=7,next_month=11},{previous=5,next_day=null,next_month=null},
        {previous=null,next_day=null,next_month=null},{previous=null,next_day=null,next_month=null},
      },{contains={'CAST(DATEADD(','AS DATE)','GROUP BY'}}),
      query('shifted_hour','hour_shift',{
        {shifted='2026-01-01T01:00:00Z'},{shifted='2026-01-02T01:00:00Z'},
        {shifted='2026-02-01T01:00:00Z'},{shifted='2026-01-01T01:00:00Z'},
      },{excludes={'AS DATE)'}}),
      query('constants','constant_fields',{
        {zero=0,flag=false,note='',price_amount=7,price_currency='usd',fixed_amount=0,fixed_currency='usd'},
        {zero=0,flag=false,note='',price_amount=null,price_currency='usd',fixed_amount=0,fixed_currency='usd'},
      -- The only filter drops read rows with a null declared key.
      },{contains={'"constant_table"','ARRAY_CONSTRUCT(','."ID" IS NOT NULL'},excludes={'JOIN'},counts={WHERE=1}}),
      query('decoder','literal_decoder_type',{{id='first',status='closed'},{id='other',status='open'}},{
        contains={"'closed'","'open'"},excludes={'"STATUS"'},
      }),
      query('callable','callable_union_output',{{amount=5},{amount=2}},{contains={'UNION','CASE'},columns={'amount'}}),
      query('runtime','runtime_column',{{id='row',_runtime=3}},{contains={'"_RUNTIME"','AS "_runtime"'}}),
      query('borrowed','classification',{{kind='positive',label='builder'}},{contains={'CASE'}}),
      query('grouped','grouped_amount',{{total=5}},{contains={'GROUP BY'}}),
      query('cases','case_output',{{flag=false,absent=null,amount=5,certain=5}},{
        contains={'FALSE','NULL','CASE'},excludes={'JOIN'},
        column_types={flag={type='false'},absent={nullable=true},amount={nullable=true},certain={nullable=false}},
      }),
      query('defined','optional_source',{{optional='present'}},{
        contains={'IS NOT NULL'},columns={'optional'},column_types={optional={type='String',nullable=false}},
      },{{only={'optional'}}}),
      query('id_display','parameterized_facts',{{label=5},{label=5}},{columns={'label'}},{{only={'label'}}}),
      query('id_count','hidden_id_count',{{total=2}},{
        contains={':identity_salt'},parameter_names={'identity_salt'},
      }),
      query('reverse_builder','reverse_builder_item',{{id='row',amount=4.25}},{
        contains={'"fixture"."reverse_builder"','"PUBLIC_ID"',' / 100'},fields={['/dialect']='snowflake'},
      }),
      query('conversion','converted_outputs',nil,{
        contains={'1000','YYYY-MM-DD','999.99','needle','hour','UTC'},
        columns={'elapsed','epoch','has_text','hour','numeric','parsed','rounded','year_number','zone'},
      }),
      query('partial','partial',{
        {country='DE',day=day,level='country,day',amount=5},
        {country='FR',day=day,level='country,day',amount=7},
        {country='FR',day=tomorrow,level='country,day',amount=9},
        {country='all',day=day,level='day',amount=12},
        {country='all',day=tomorrow,level='day',amount=9},
      },{column_types={day={nullable=false},level={nullable=false},amount={nullable=true}}}),
      query('full','full',{
        {country='DE',day=day:sub(1,10),level='country,day',amount=5},
        {country='FR',day=day:sub(1,10),level='country,day',amount=7},
        {country='FR',day=tomorrow:sub(1,10),level='country,day',amount=9},
        {country='all',day=day:sub(1,10),level='day',amount=12},
        {country='all',day=tomorrow:sub(1,10),level='day',amount=9},
        {country='DE',day='all',level='country',amount=5},
        {country='FR',day='all',level='country',amount=16},
        {country='all',day='all',level='',amount=21},
      },{contains={'UNION','GROUP BY','TO_CHAR(','THEN CAST(TO_TIMESTAMP_TZ(','AS DATE)'}}),
      query('ordinary_total','ordinary_total',{{observations=3}},{
        fields={['/inspection/dimension/type/name']='Unit'},
      }),
    },
  }},
}
