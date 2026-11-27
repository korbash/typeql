-- SQL shape checks previously made from Lua, with independent SQLite rows.
local null = require('typeql.json').null
local namespace = 'sql.compile_contracts'
local function seed(name, columns, rows)
  local fields = {}
  for _, column in ipairs(columns) do
    local kind = column == 'day' and 'date' or 'any'
    fields[#fields+1] = {name=column,kind=kind}
  end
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
        structure={["column:PROPERTY"]={min=1}},column_types={name={type='String'},kind={type='Number'},property={type='Bool'}},
      }),
      query('summary','summary_display',{{count=2}},{structure={["function:COUNT"]={min=1}}}),
      query('selected','selected_source',{{id='visible'}},{structure={["column:ID"]={min=1},["column:HIDDEN"]=0}},{{only={'id'}}}),
      failure('hidden','hidden_read','metric hidden has no explicitly selected physical binding'),
      query('subtotals','all_sites',{{sensors=2,repeat_sensors=1}},{structure={["set:union"]={min=1},["clause:group_by"]={min=1},["function:COUNT_ONE"]={min=1}}}),
      query('product','display_product',{
        {amount=6,optional_amount=null,enabled=false,label='a'},{amount=10,optional_amount=5,enabled=true,label='b'},
      },{structure={["column:OPTIONAL_CURRENCY"]={min=1},["table:\"fixture\".\"flat_products\""]={min=1}},metrics={array_values=0}}),
      query('roles','joined_roles',roles,{structure={["join:cross"]={min=1},["alias:buyer_email"]={min=1},["alias:seller_email"]={min=1}}}),
      failure('unbound','unbound','no explicitly selected physical implementation'),
      query('renamed','label_provider',{{labelled='hello',is_bot=false}},{structure={["function:LOWER"]={min=1},["alias:labelled"]={min=1}}},
        {{only={'label','is_bot'}},{rename={label='labelled'}}}),
      query('aliases','membership_aliases',{{id='a'},{id='b'}},{structure={["clause:where"]={min=1}}},{{only={'id'}}}),
      query('classification','classification_outputs',{{tech='cv'},{tech='cv'},{tech='lite'}},{structure={["set:union"]={min=1}},contains={"'cv'","'lite'"}}),
      query('coalesced','classification_fallback',{{tech='cv'},{tech='lite'}},{structure={["function:COALESCE"]={min=1}}}),
      query('subset','subset_output',{{twice=30}},{structure={["clause:where"]={min=1}},columns={'twice'},
        numeric_operations={{operator='>',right='10'},{operator='*',right='2'}}},
        {{only={'double'}},{rename={double='twice'}}}),
      query('selected_union','subset_deals',{{id=1},{id=2}},{structure={["clause:where"]={min=1}}},{{only={'id'}}}),
      query('partitions','named_subset_outputs',{{double=10},{double=30}},{structure={["set:union"]={min=1}},
        numeric_operations={{operator='<',right='10'},{operator='>=',right='10'}}}),
      query('navigation','actor_detail',{{title=null},{title='Interactive'},{title=null}},{
        structure={["join:fact"]={min=1},["join:left"]={min=1}},columns={'title'},
      }),
      query('finite_actor','finite_bot_kind',{{kind='interactive'},{kind='worker'}},{structure={["alias:kind"]={min=1}}},{{rename={bot_type='kind'}}}),
      query('present','confirmed_users',{{id=1},{id=2}},{structure={["predicate:is_not_null"]={min=1},["rhs:= TRUE"]=0}},{{only={'id'}}}),
      query('normalized','normalized_user',{{id=1,email='alice@example.org'}},{
        structure={["column:USER_ID"]={min=1},["column:NORMALIZED"]={min=1},["function:LOWER"]=0},
      }),
      query('inverse','buyer_email_output',{{buyer=1},{buyer=null},{buyer=null}},{structure={["join:left"]={min=1},["column:BUYER_EMAIL"]={min=1},["column:EMAIL"]={min=1}}}),
      query('temporal_literal','typed_literals',{{stamp='2026-06-01T00:00:00Z',equal=true}},{
        contains={"TO_TIMESTAMP_TZ('2026-06-01T00:00:00Z')"},
      }),
      query('manager_case','case_manager_rows',{
        {status='other',is_active=false,admin_name='Boris'},
        {status='active',is_active=true,admin_name=null},
      },{
        fields={['/sql']=[=[
WITH
"__typeql_raw_read_18615d29e1b4" AS (
  SELECT
    "read_18615d29e1b4"."ACTIVE" AS "ACTIVE",
    "read_18615d29e1b4"."ID" AS "ID",
    "read_18615d29e1b4"."MANAGER_ID" AS "MANAGER_ID",
    "read_18615d29e1b4"."NAME" AS "NAME"
  FROM "fixture"."case_users" AS "read_18615d29e1b4"
),

"__typeql_1_read_18615d29e1b4" AS (
  SELECT
    "read_18615d29e1b4"."MANAGER_ID" AS "MANAGER_ID",
    "read_18615d29e1b4"."ACTIVE" AS "ACTIVE",
    "read_18615d29e1b4"."ID" AS "ID",
    "read_18615d29e1b4"."NAME" AS "NAME"
  FROM "__typeql_raw_read_18615d29e1b4" AS "read_18615d29e1b4"
  WHERE "read_18615d29e1b4"."ID" IS NOT NULL
),

"__typeql_3_rows" AS (
  SELECT
    "b2"."ID" AS "metric_id_2"
  FROM "__typeql_1_read_18615d29e1b4" AS "b2"
  WHERE (NOT COALESCE("b2"."ACTIVE", FALSE))
),

"__typeql_5_members" AS (
  SELECT DISTINCT "candidates"."metric_id_2" AS "__value"
  FROM "__typeql_3_rows" AS "candidates"
  WHERE ("candidates"."metric_id_2" IS NOT NULL)
),

"__typeql_6_rows" AS (
  SELECT
    "b2"."ID" AS "metric_id_2",
    "b2"."MANAGER_ID" AS "metric_manager_id_3"
  FROM "__typeql_1_read_18615d29e1b4" AS "b2"
  WHERE "b2"."ACTIVE"
),

"__typeql_8_members" AS (
  SELECT DISTINCT "candidates"."metric_id_2" AS "__value"
  FROM "__typeql_6_rows" AS "candidates"
  WHERE ("candidates"."metric_id_2" IS NOT NULL)
),

"__typeql_15_expression_input" AS (
  SELECT
    "inverse_1"."ID" AS "__typeql_src_1",
    "member_2"."__value" AS "__typeql_src_2",
    "inverse_1"."NAME" AS "__typeql_src_3",
    "member_4"."__value" AS "__typeql_src_4"
  FROM "__typeql_6_rows" AS "q1"
  LEFT JOIN "__typeql_1_read_18615d29e1b4" AS "inverse_1" ON "q1"."metric_manager_id_3" = "inverse_1"."ID"
  LEFT JOIN "__typeql_5_members" AS "member_2" ON "inverse_1"."ID" = "member_2"."__value"
  LEFT JOIN "__typeql_8_members" AS "member_4" ON "inverse_1"."ID" = "member_4"."__value"
),

"__typeql_16_shared_expression" AS (
  SELECT
    "__typeql_row_input"."__typeql_src_1" AS "__typeql_src_1",
    "__typeql_row_input"."__typeql_src_2" AS "__typeql_src_2",
    "__typeql_row_input"."__typeql_src_3" AS "__typeql_src_3",
    CASE WHEN COALESCE(CASE WHEN ("__typeql_row_input"."__typeql_src_1" IS NULL) THEN CAST(NULL AS BOOLEAN) ELSE ("__typeql_row_input"."__typeql_src_4" IS NOT NULL) END, FALSE) THEN 'active' ELSE 'other' END AS "__typeql_expression_9"
  FROM "__typeql_15_expression_input" AS "__typeql_row_input"
)

SELECT
  CASE WHEN COALESCE(CASE WHEN ("__typeql_row_input"."__typeql_src_1" IS NULL) THEN CAST(NULL AS BOOLEAN) ELSE ("__typeql_row_input"."__typeql_src_2" IS NOT NULL) END, FALSE) THEN "__typeql_row_input"."__typeql_src_3" ELSE CAST(NULL AS VARCHAR) END AS "admin_name",
  COALESCE(("__typeql_row_input"."__typeql_expression_9" = 'active'), FALSE) AS "is_active",
  "__typeql_row_input"."__typeql_expression_9" AS "status"
FROM "__typeql_16_shared_expression" AS "__typeql_row_input"]=]},
        column_types={status={type='"active" | "other"',nullable=false},is_active={type='Bool',nullable=false},
          admin_name={type='Null | String',nullable=true}},
      }),
      query('calendar','shifted_amount',{
        {previous=null,next_day=7,next_month=11},{previous=5,next_day=null,next_month=null},
        {previous=null,next_day=null,next_month=null},{previous=null,next_day=null,next_month=null},
      },{structure={["function:DATEADD"]={min=1},["cast:DATE"]={min=1},["clause:group_by"]={min=1}}}),
      query('shifted_hour','hour_shift',{
        {shifted='2026-01-01T01:00:00Z'},{shifted='2026-01-02T01:00:00Z'},
        {shifted='2026-02-01T01:00:00Z'},{shifted='2026-01-01T01:00:00Z'},
      },{output_functions={shifted='DATEADD'}}),
      query('constants','constant_fields',{
        {zero=0,flag=false,note='',price_amount=7,price_currency='usd',fixed_amount=0,fixed_currency='usd'},
        {zero=0,flag=false,note='',price_amount=null,price_currency='usd',fixed_amount=0,fixed_currency='usd'},
      -- The only filter drops read rows with a null declared key.
      },{structure={["table:\"fixture\".\"constant_table\""]={min=1},["projection:OPTIONAL"]={min=1},["not_null_column:ID"]={min=1},["clause:where"]=1,["join:all"]=0,["function:ARRAY_CONSTRUCT"]=0,["function:GET"]=0}}),
      query('decoder','literal_decoder_type',{{id='first',status='closed'},{id='other',status='open'}},{
        structure={["column:STATUS"]=0},contains={"'closed'","'open'"},
      }),
      query('callable','callable_union_output',{{amount=5},{amount=2}},{structure={["set:union"]={min=1},["expression:case"]={min=1}},columns={'amount'}}),
      query('runtime','runtime_column',{{id='row',_runtime=3}},{structure={["column:_RUNTIME"]={min=1},["alias:_runtime"]={min=1}}}),
      query('borrowed','classification',{{kind='positive',label='builder'}},{structure={["expression:case"]={min=1}}}),
      query('grouped','grouped_amount',{{total=5}},{structure={["clause:group_by"]={min=1}}}),
      query('cases','case_output',{{flag=false,absent=null,amount=5,certain=5}},{
        structure={["literal:false"]={min=1},["literal:null"]={min=1},["expression:case"]={min=1},["join:all"]=0},
        column_types={flag={type='false'},absent={nullable=true},amount={nullable=true},certain={nullable=false}},
      }),
      query('defined','optional_source',{{optional='present'}},{
        structure={["predicate:is_not_null"]={min=1}},columns={'optional'},column_types={optional={type='String',nullable=false}},
      },{{only={'optional'}}}),
      query('id_display','parameterized_facts',{{label=5},{label=5}},{columns={'label'}},{{only={'label'}}}),
      query('id_count','hidden_id_count',{{total=2}},{
        contains={':identity_salt'},parameter_names={'identity_salt'},
      }),
      query('reverse_builder','reverse_builder_item',{{id='row',amount=4.25}},{
        structure={["column:PUBLIC_ID"]={min=1}},contains={'"fixture"."reverse_builder"',' / 100'},fields={['/dialect']='snowflake'},
      }),
      query('conversion','converted_outputs',nil,{
        contains={'1000','YYYY-MM-DD','999.99','needle','hour','UTC'},
        columns={'elapsed','epoch','has_text','hour','numeric','parsed','rounded','year_number','zone'},
      }),
      query('partial','partial',{
        {country='DE',day=day:sub(1,10),level='country,day',amount=5},
        {country='FR',day=day:sub(1,10),level='country,day',amount=7},
        {country='FR',day=tomorrow:sub(1,10),level='country,day',amount=9},
        {country='all',day=day:sub(1,10),level='day',amount=12},
        {country='all',day=tomorrow:sub(1,10),level='day',amount=9},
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
      },{structure={["set:union"]={min=1},["clause:group_by"]={min=1},["function:TO_CHAR"]={min=1},["cast:DATE"]={min=1}},contains={"'YYYY-MM-DD'"}}),
      query('ordinary_total','ordinary_total',{{observations=3}},{
        fields={['/inspection/dimension/type/name']='Unit'},
      }),
    },
  }},
}
