-- Saved models for the former Lua compile assertions.
local fixture_readings, fixture_grouped_report = tq.use('fixture_readings'), tq.use('fixture_grouped_report')
local saved, sql_fixtures = tq.use('fixture_saved_support'), tq.use('sql_fixtures')
local namespace = 'sql.compile_contracts'
local queries = tq.namespace(namespace)
local function scope(name) return tq.namespace(namespace .. '.' .. name) end
tq.set_default_namespace(scope('group_keys'))
tq.use('JoinRoleInputs', {only={'email','identifier'}})
tq.use('ActorNavigationDetails', {only={'title'}})

-- Ordinary base properties use their names as physical columns.
do
  local ns=scope('ordinary_names')
  ns.Row=tq.dimension{key = tq.String}
  local Row=ns.Row:with_namespace(ns)
  Row.identifier = Row.id.key[1]
  Row:declare('name',tq.String)
  Row:declare('kind',tq.Number)
  Row:declare('property',tq.Bool)
  saved.bind(ns.Row,Row,{'id','name','kind','property'},'ordinary_names')
  queries.ordinary = Row
end

-- A nested tuple field projects its underlying aggregate.
do
  local ns=scope('summary_source')
  ns.Item=tq.dimension{key = tq.String}
  local Item=ns.Item:with_namespace(ns)
  Item.identifier = Item.id.key[1]
  saved.bind(ns.Item,Item,{'id'},'summary_source')
  local out=tq.Unit:with_namespace(scope('summary'))
  local count=Item:count()
  collectgarbage('collect')
  out.summary=tq.tuple{count=count,label='summary'}
  local display=tq.Unit:with_namespace(scope('summary_display'))
  display.count=out.summary.count
  queries.summary = tq.Unit
end

-- Only explicitly selected properties have physical columns.
do
  local ns=scope('selected_source')
  ns.Item=tq.dimension{key = tq.String}
  local Item=ns.Item:with_namespace(ns)
  Item.identifier = Item.id.key[1]
  Item:declare('hidden',tq.Number)
  local Selected=Item:with_namespace(ns:only{'identifier'})
  saved.bind(ns.Item,Selected,{'id'},'selected_source')
  local out=Item:with_namespace(scope('hidden_read'))
  out.value=Item.hidden
  queries.selected = Item
  queries.hidden = Item
end

-- The compiler preserves the level of nested subtotals.
do
  local Reading, columns = fixture_readings.build('per_sensor')
  local report = fixture_grouped_report.build
  local rows = report(Reading, columns,
    function(input) return {site=input.country,sensor=input.sensor} end,
    {'sensor','site'}, {{'sensor'},{'sensor','site'}},
    {readings=function(input,key) return input:count{by=key} end})
  local selected=rows:filter(rows.level:eq('sensor'))
  local total=tq.Unit:with_namespace(scope('all_sites'))
  total.sensors=selected:count()
  total.repeat_sensors=selected:filter(rows.readings:at(selected):gte(2)):count()
  queries.subtotals = tq.Unit
end

-- Named products retain nullable decoded fields and role-qualified joins.
do
  local ns=scope('product_recovery')
  ns.Row=tq.dimension{key = tq.Number}
  local Row=ns.Row:with_namespace(ns)
  local price=tq.product{amount=tq.Number,currency=tq.String}
  local record=tq.product{enabled=tq.Bool,label=tq.String,price=price}
  Row.identifier = Row.id.key[1]
  Row:declare('payload',record)
  Row:declare('optional_currency',tq.String|nil)
  -- The optional price shares the stored amount: it is a formula over the
  -- stored properties, and the nested payload is assembled from its columns.
  Row.optional=Row.optional_currency:is_not():choose(tq.tuple{amount=Row.payload.price.amount,currency=Row.optional_currency:coalesce('usd')},nil)
  local source=ns.Row:materialized_as{database='fixture',table='flat_products'}
  source.ID=Row.id.key[1]
  source.ENABLED=Row.payload.enabled
  source.LABEL=Row.payload.label
  source.AMOUNT=Row.payload.price.amount
  source.CURRENCY=Row.payload.price.currency
  source.OPTIONAL_CURRENCY=Row.optional_currency
  ns.FLAT_PRODUCTS=source
  Row:require_storage{from = {ns.FLAT_PRODUCTS}}
  local out=Row:with_namespace(scope('display_product'))
  out.amount=Row.payload.price.amount*2
  out.optional_amount=Row.optional.amount
  out.enabled=Row.payload.enabled
  out.label=Row.payload.label
  queries.product = Row
end

-- Same-domain buyer and seller are separate roles.
do
  local ns=tq.namespace('JoinRoleInputs')
  ns.User=tq.dimension{key = tq.String}
  ns.Flag=tq.dimension{key = tq.Bool}
  local User=ns.User:with_namespace(ns)
  local Flag=ns.Flag:with_namespace(ns)
  User.identifier = User.id.key[1]
  User:declare('email',tq.String)
  Flag.identifier = Flag.id.key[1]
  saved.bind(ns.User,User,{'id','email'},'join_users')
  saved.bind(ns.Flag,Flag,{'id'},'join_flags',{{id=false},{id=true}})
  local grid=tq.product{buyer=ns.User,seller=ns.User,enabled=ns.Flag}
  local Buyer,Seller=grid.buyer,grid.seller
  queries:with_fields_in(scope("join_projections")).roles=grid
  local out=queries.roles:with_namespace(scope("joined_roles"))
  out.buyer_email=Buyer.email
  out.seller_email=Seller.email
  out.enabled_value=grid.enabled.id.key[1]
end

-- An unbound nominal product cannot be displayed.
do
  local ns = scope("unbound")
  ns.A = tq.dimension{key = tq.Integer}
  local product = tq.product{buyer=ns.A,seller=ns.A}
  queries:with_fields_in(scope("unbound_projections")).unbound=product
  queries.unbound:with_namespace(ns).buyer_fact=product.buyer
end

-- Rename a published formula at display without changing its computation.
do
  local ns=scope('imported_formulas')
  ns.User=tq.dimension{key = tq.String}
  ns.Bot=tq.dimension{key = tq.String}
  local User=ns.User:with_namespace(ns)
  User.identifier = User.id.key[1]
  saved.bind(ns.User,User,{'id'},'external_users')
  local provider=scope('label_provider')
  User:with_namespace(provider).label=User.id.key[1]:lower()
  local Bot=ns.Bot:with_namespace(ns)
  Bot.identifier = Bot.id.key[1]
  saved.bind(ns.Bot,Bot,{'id'},'external_bots')
  local actor=tq.one_of{ns.User,ns.Bot}
  actor.is_bot=actor:is(ns.Bot)
  ns:with_fields_in(provider).Actor=actor
  queries.renamed = User
end

-- Equivalent aliases can be compared in a filter.
do
  local ns=scope('membership_aliases')
  ns.User=tq.dimension{key = tq.String}
  local User=ns.User:with_namespace(ns)
  User.identifier = User.id.key[1]
  saved.bind(ns.User,User,{'id'},'membership_alias_users',{{id='a'},{id='b'}})
  local aliases=scope('fact_aliases')
  local out=User:with_namespace(aliases)
  out.user=User.id.key[1]:inverse(User.id.key[1])
  out.user_id=out.user
  queries.aliases = User:filter(out.user:is(out.user_id))
end

-- Disjoint alternatives remain explicit even when one key repeats.
do
  local schema=scope('classification_inputs')
  schema.A=tq.dimension{key = tq.Number}
  schema.B=tq.dimension{key = tq.Number}
  local A,B=schema.A:with_namespace(schema),schema.B:with_namespace(schema)
  A.identifier = A.id.key[1]
  A:declare('optional',tq.String|nil)
  B.identifier = B.id.key[1]
  saved.bind(schema.A,A,{'id','optional'},'classification_a',{{id=0},{id=5,optional=''}})
  saved.bind(schema.B,B,{'id'},'classification_b',{{id=0}})
  local cases=scope('classification_outputs')
  local union=tq.one_of{A,B}
  union.tech=union:case{{union:is(A),'cv'},{union:is(B),'lite'}}
  local nullable=A:case{{A.id.key[1]:is(0),'cv'}}
  local classified=A:with_namespace(scope('classification_fallback'))
  local fallback=nullable:coalesce('lite')
  classified.tech=fallback
  queries:with_fields_in(cases).classification = union
  queries.coalesced = A
end

-- A renamed projection retains its exact filtered population.
do
  local schema=scope('subset_deals')
  schema.Deal=tq.dimension{key = tq.Number}
  local Deal=schema.Deal:with_namespace(schema)
  Deal.identifier = Deal.id.key[1]
  Deal:declare('amount',tq.Number)
  saved.bind(schema.Deal,Deal,{'id','amount'},'subset_deals',{{id=1,amount=5},{id=2,amount=15}})
  local selected=Deal:filter(Deal.amount:gt(0))
  local expensive=selected:filter(Deal.amount:gt(10))
  local fields=scope('subset_output')
  expensive.double=Deal.amount*2
  local combined=tq.one_of{selected,expensive}
  queries:with_fields_in(fields).subset = expensive
  queries.selected_union = combined
end

-- Both named filter branches stay visible in the union.
do
  local ns=scope('named_subsets')
  ns.Deal=tq.dimension{key = tq.Number}
  local Deal=ns.Deal:with_namespace(ns)
  Deal.identifier = Deal.id.key[1]
  Deal:declare('amount',tq.Number)
  saved.bind(ns.Deal,Deal,{'id','amount'},'named_subsets',{{id=1,amount=5},{id=2,amount=15}})
  ns.Cheap=Deal:filter(Deal.amount:lt(10))
  ns.Expensive=Deal:filter(Deal.amount:gte(10))
  ns.Selected=tq.one_of{ns.Cheap,ns.Expensive}
  local result=ns.Selected:with_namespace(scope('named_subset_outputs'))
  result.double=ns.Selected:case{{ns.Selected:is(ns.Cheap),Deal.amount*2},{ns.Selected:is(ns.Expensive),Deal.amount*2}}
  queries.partitions = ns.Selected
end

-- Navigation through a nested sum uses the selected inverse identity.
do
  local ns=tq.namespace('ActorNavigationDetails')
  local fixture=sql_fixtures
  local function catalog(name, properties, rows)
    return fixture.catalog(ns, 'actor_navigation', name, tq.String, properties, rows)
  end
  local Kind,kind=catalog('Kind',{title=tq.String,comment=tq.String},{{id='interactive',title='Interactive',comment='Requests'}})
  local Bot,bot=catalog('Bot',{kind_key=tq.String},{{id='shared',kind_key='interactive'}})
  local User=catalog('User',{email=tq.String},{{id='shared',email='shared@example.test'}})
  local Service=catalog('Service',{},{{id='service'}})
  local metrics=scope('actor_kind')
  Bot:with_namespace(metrics).bot_type=kind.id.key[1]:inverse(bot.kind_key)
  local Actor=tq.one_of{User,Bot}
  local AnyActor=tq.one_of{Actor,Service}
  local nested=AnyActor:with_namespace(metrics).bot_type
  AnyActor.title=nested.title
  queries:with_fields_in(scope('actor_detail')).navigation = AnyActor
end

-- Finite actor labels remain available under renaming.
do
  local ns=scope('finite_actor_types')
  local fixture=sql_fixtures
  local function catalog(name, properties, rows)
    return fixture.catalog(ns,'finite_actor_types',name,tq.String,properties,rows)
  end
  local Bot,bot=catalog('Bot',{kind_key=tq.String},{{id='shared',kind_key='interactive'},{id='bot',kind_key='worker'}})
  local metrics=scope('finite_bot_kind')
  local public=Bot:with_namespace(metrics)
  public.bot_type=Bot:case{{bot.kind_key:is('interactive'),'interactive'},default='worker'}
  queries.finite_actor = Bot
end

-- Defined includes false and excludes absent booleans.
do
  local ns=scope('confirmed_users')
  ns.User=tq.dimension{key = tq.Number}
  local User=ns.User:with_namespace(ns)
  User.identifier = User.id.key[1]
  User:declare('confirmed',tq.Bool|nil)
  saved.bind(ns.User,User,{'id','confirmed'},'confirmed_users')
  queries.present = User.confirmed:defined()
end

-- An explicit inverse reads stored normalization without recomputing it.
do
  local ns=scope('normalized_user')
  ns.User=tq.dimension{key = tq.Number}
  local User=ns.User:with_namespace(ns)
  User.identifier = User.id.key[1]
  User:declare('email',tq.String)
  local source=ns.User:materialized_as{database='fixture',table='normalized_users'}
  source.USER_ID=User.id.key[1]
  -- Stored emails are already lower-case: the trusted inverse is the identity.
  source.NORMALIZED=User.email:lower():with_inverse(function(v) return v end)
  ns.NORMALIZED_USERS=source
  User:require_storage{from = {ns.NORMALIZED_USERS}}
  queries.normalized = User
end

-- Reference recovery uses the declared inverse key.
do
  local ns=scope('buyer_emails')
  ns.User=tq.dimension{key = tq.Number}
  ns.Deal=tq.dimension{key = tq.Number}
  local User,Deal=ns.User:with_namespace(ns),ns.Deal:with_namespace(ns)
  User.identifier = User.id.key[1]
  User:declare('email',tq.String,{inverse=true})
  Deal.deal_id = Deal.id.key[1]
  Deal:declare('buyer_email',tq.String|nil)
  saved.bind(ns.User,User,{'id','email'},'users_by_email')
  saved.bind(ns.Deal,Deal,{'deal_id','buyer_email'},'deals_by_email')
  local buyer=User.email:inverse(Deal.buyer_email)
  local ns_out=scope('buyer_email_output')
  local out=Deal:with_namespace(ns_out)
  out.buyer=buyer
  queries.inverse = Deal
end

-- A DateTime literal retains its canonical timestamp.
do
  local value = tq.value(tq.Time, '2026-06-01')
  local out = tq.Unit:with_namespace(scope('typed_literals'))
  out.stamp = value
  out.equal = out.stamp:eq(tq.value(tq.Time,'2026-06-01T00:00:00Z'))
  queries.temporal_literal = tq.Unit
end

-- Membership case tests the manager fact, while both outputs stay on Active.
do
  local ns=scope('case_manager_inputs')
  ns.User=tq.dimension{key = tq.Number}
  local User=ns.User:with_namespace(ns)
  User.identifier = User.id.key[1]
  User:declare('manager_id',tq.Number)
  User:declare('name',tq.String)
  User:declare('active',tq.Bool)
  saved.bind(ns.User,User,{'id','manager_id','name','active'},'case_users')
  ns.Active=User:filter(User.active)
  local Active=ns.Active
  local Admin=User:filter(User.active:is_not(true))
  local input=Active:with_namespace(scope('case_manager_metrics'))
  input.manager=User.id.key[1]:inverse(Active:with_namespace(ns).manager_id)
  local out=Active:with_namespace(scope('case_manager_rows'))
  out.status=Active:case{{input.manager:is(Active),'active'},default='other'}
  out.is_active=out.status:is('active')
  out.admin_name=Active:case{{input.manager:is(Admin),input.manager:with_namespace(ns).name}}
  queries.manager_case=Active
end

-- Temporal shifts for a compound lookup preserve date and hour precision.
do
  local schema=scope('calendar_lookup')
  schema.Event=tq.dimension{key = tq.Number}
  local Event=schema.Event:with_namespace(schema)
  Event.identifier = Event.id.key[1]
  Event:declare('day',tq.Day)
  Event:declare('category',tq.String)
  Event:declare('amount',tq.Number)
  saved.bind(schema.Event,Event,{'id','day','category','amount'},'calendar_events')
  local key=tq.tuple{day=Event.day,category=Event.category}
  local total=Event.amount:sum{by=key}
  local out=Event:with_namespace(scope('shifted_amount'))
  local previous=Event.day-tq.days(1)
  local next_day=tq.days(1)+Event.day
  local next_month=Event.day+tq.months(1)
  out.previous=total:at(tq.tuple{day=previous,category=Event.category})
  out.next_day=total:at(tq.tuple{day=next_day,category=Event.category})
  out.next_month=total:at(tq.tuple{day=next_month,category=Event.category})
  local hour=Event:with_namespace(scope('hour_shift'))
  hour.shifted=Event.day+tq.hours(1)
  queries.calendar = Event
  queries.shifted_hour = Event
end

-- Constant and mixed tuples stay on the declared row domain.
do
  local schema=scope('constant_table')
  schema.Row=tq.dimension{key = tq.Number}
  local Row=schema.Row:with_namespace(schema)
  Row.identifier = Row.id.key[1]
  Row:declare('optional',tq.Number|nil)
  saved.bind(schema.Row,Row,{'id','optional'},'constant_table')
  local out=Row:with_namespace(scope('constant_fields'))
  local tuples=Row:with_namespace(scope('constant_tuples'))
  tuples.price=tq.tuple{amount=Row.optional,currency='usd'}
  tuples.fixed=tq.tuple{amount=0,currency='usd'}
  out.zero=0
  out.flag=false
  out.note=''
  out.price_amount=tuples.price.amount
  out.price_currency=tuples.price.currency
  out.fixed_amount=tuples.fixed.amount
  out.fixed_currency=tuples.fixed.currency
  queries.constants = Row
end

-- Exact literals of a formula need no stored status column.
do
  local ns=scope('literal_decoder_type')
  ns.Item=tq.dimension{key = tq.String}
  local Item=ns.Item:with_namespace(ns)
  Item.identifier = Item.id.key[1]
  Item.status=Item:case{{Item.id.key[1]:is('first'),'closed'},default='open'}
  saved.bind(ns.Item,Item,{'id'},'raw_items')
  queries.decoder = Item
end

-- A namespace callable can return the classified union display.
do
  local schema=scope('callable_sources')
  schema.Item=tq.dimension{key = tq.Number}
  schema.Archive=tq.dimension{key = tq.Number}
  local Item=schema.Item:with_namespace(schema)
  local Archive=schema.Archive:with_namespace(schema)
  Item.identifier = Item.id.key[1]
  Archive.identifier = Archive.id.key[1]
  Item:declare('amount',tq.Number)
  Archive:declare('amount',tq.Number)
  local bind=saved.bind
  bind(schema.Item,Item,{'id','amount'},'current_items',{{id=1,amount=5}})
  bind(schema.Archive,Archive,{'id','amount'},'archived_items',{{id=1,amount=2}})
  local ns=tq.namespace('CallableUnionQuery')
  ns.Items=tq.one_of{Item,Archive}
  local out=ns.Items:with_namespace(scope('callable_union_output'))
  out.amount=ns.Items:case{{ns.Items:is(Item),Item.amount},{ns.Items:is(Archive),Archive.amount}}
  ns.query=function() return out end
  queries.callable = ns.query()
end

-- A reserved-looking physical column is data.
do
  local ns=scope('runtime_column')
  ns.Item=tq.dimension{key = tq.String}
  local Item=ns.Item:with_namespace(ns)
  Item.identifier = Item.id.key[1]
  Item:declare('_runtime',tq.Number)
  saved.bind(ns.Item,Item,{'id','_runtime'},'runtime_named_storage')
  queries.runtime = Item
end

-- Method calls retain their classification and grouping plans.
do
  local ns=scope('builtin_formula_input')
  ns.Item=tq.dimension{key = tq.Number}
  local Item=ns.Item:with_namespace(ns)
  Item.identifier = Item.id.key[1]
  Item:declare('amount',tq.Number)
  saved.bind(ns.Item,Item,{'id','amount'},'formula_items',{{id=1,amount=5}})
  local amount=Item.amount
  local condition=amount:gt(0)
  local classified=condition:choose('positive','other')
  local total=amount:sum{by=Item.id.key[1]}
  local out=Item:with_namespace(scope('classification'))
  out.kind=classified
  local built=Item.id.key[1]:literal('builder')
  out.label=built
  local grouped=total:defined()
  grouped.total=total
  queries.borrowed = Item
  queries:with_fields_in(scope('grouped_amount')).grouped = grouped
end

-- Ordered cases keep false and nullable branches in the source rows.
do
  local ns=scope('case_rows')
  ns.Row=tq.dimension{key = tq.Number}
  local Row=ns.Row:with_namespace(ns)
  Row.identifier = Row.id.key[1]
  Row:declare('amount',tq.Number)
  saved.bind(ns.Row,Row,{'id','amount'},'case_rows',{{id=1,amount=5}})
  local result=Row:with_namespace(scope('case_output'))
  result.flag=Row:case{{true,false},default=true}
  result.absent=Row:case{{true,nil},default=1}
  result.amount=Row:case{{false,0},{Row.amount:gt(0),Row.amount},default=nil}
  result.certain=Row:case{{true,Row.amount},default=0}
  queries.cases = Row
end

-- Defined projection narrows optional values.
do
  local schema=scope('optional_source')
  schema.Item=tq.dimension{key = tq.Number}
  local Item=schema.Item:with_namespace(schema)
  Item.identifier = Item.id.key[1]
  Item:declare('optional',tq.String|nil)
  saved.bind(schema.Item,Item,{'id','optional'},'optional_items',{{id=1,optional='present'},{id=2}})
  local selected = Item.optional:defined()
  queries.defined = selected
end

-- Explicit inverse identity needs its parameter even when ID is hidden.
do
  local schema=scope('parameterized_facts')
  schema.Row=tq.dimension{key = tq.Number}
  local Row=schema.Row:with_namespace(schema)
  Row.stored_id = Row.id.key[1]
  Row:declare('label',tq.Number)
  -- with_inverse accepts literals only: the salted id is a formula over the
  -- stored id (logs/T3c/bugs.md T3c-5).
  Row.identifier=Row.stored_id+tq.Number:parameter('identity_salt','Offset applied to fact IDs')
  saved.bind(schema.Row,Row,{'stored_id','label'},'parameterized_facts',{{stored_id=1,label=5},{stored_id=2,label=5}})
  local first=Row:filter(Row.identifier:lte(8))
  local second=Row:filter(Row.identifier:gte(8))
  local both=tq.one_of{first,second}
  local count=tq.Unit:with_namespace(scope('hidden_id_count'))
  count.total=both:count()
  queries.id_display = both
  queries.id_count = tq.Unit
end

-- A stored multiple of a property is inverted by rule 5.
do
  local ns = scope('reverse_builder_item')
  ns.Item = tq.dimension{key = tq.String}
  local Item = ns.Item:with_namespace(ns)
  Item.identifier = Item.id.key[1]
  Item:declare('amount',tq.Number)
  local source = ns.Item:materialized_as{database='fixture',table='reverse_builder'}
  source.PUBLIC_ID = Item.id.key[1]
  source.AMOUNT_CENTS = Item.amount * 100
  ns.REVERSE_BUILDER = source
  Item:require_storage{from = {ns.REVERSE_BUILDER}}
  queries.reverse_builder = Item
end

-- Conversion arguments reach the SQL dialect intact.
do
  local ns=scope('converted_inputs')
  ns.Row=tq.dimension{key = tq.Number}
  local Row=ns.Row:with_namespace(ns)
  Row.identifier = Row.id.key[1]
  Row:declare('amount',tq.Number)
  Row:declare('text',tq.String)
  Row:declare('stamp',tq.Time)
  Row:declare('clock',tq.TimeOfDay)
  Row:declare('year',tq.Year)
  saved.bind(ns.Row,Row,{'id','amount','text','stamp','clock','year'},'converted_inputs')
  local out=Row:with_namespace(scope('converted_outputs'))
  out.rounded=Row.amount:round(2)
  out.epoch=Row.amount:to_datetime{unit='millisecond'}
  out.parsed=Row.text:to_datetime{format='YYYY-MM-DD'}
  out.numeric=Row.text:to_number('999.99')
  out.has_text=Row.text:contains('needle')
  out.elapsed=Row.stamp:diff(Row.stamp,{unit='hour'})
  out.zone=Row.stamp:to_timezone('UTC')
  out.hour=Row.clock:to_hour()
  out.year_number=Row.year:to_number()
  queries.conversion = Row
end

-- Fixed and rolled axes retain their roles in the library factory.
do
  local rows, columns = fixture_readings.build('day_country')
  local report = fixture_grouped_report.build
  local function grouped(name, levels)
    local view = scope(name)
    local result = report(rows, columns,
      function(input) return {day=input.day,country=input.country} end,
      {'country','day'}, levels,
      {amount=function(input,key) return input.amount:sum{by=key} end})
    view:with_fields_in(view).Rows = result
    return view.Rows
  end
  queries.partial = grouped('partial',{{'day'},{'country','day'}})
  queries.full = grouped('full',{{},{'country'},{'day'},{'country','day'}})
  local total = tq.Unit:with_namespace(scope('ordinary_total'))
  total.observations = rows.amount:count()
  queries.ordinary_total = tq.Unit
end
