local tq = require('typeql')
local null = require('typeql.json').null

return function()
  local p = tq.project()
  local A = p:dimension { name='UnionFacts', identity=tq.Number, metrics={
    amount=tq.returns(tq.Number), optional=tq.returns(tq.Bool|tq.Null),
  } }
  local B = p:dimension { name='OtherUnionFacts', identity=tq.Number, metrics={
    amount=tq.returns(tq.Number), optional=tq.returns(tq.Bool|tq.Null),
  } }
  local a = p:table('UnionFactsStorage', {id=A.id, amount=A.amount, optional=A.optional})
  local b = p:table('OtherUnionFactsStorage', {id=B.id, amount=B.amount, optional=B.optional})
  A:from(a); B:from(b)
  local first = A:filter(A.id:lte(2))
  local second = A:filter(A.id:gte(2))
  local overlapping = tq.one_of {first, second}
  local projected = tq.one_of {first:select{'amount'}, second:select{'amount'}}
  local repeated = tq.one_of {A, A}
  local nested = tq.one_of {overlapping, A}
  local distinct = tq.one_of {A, B}
  local conflict = tq.one_of {A, A:assign{amount=A.amount+1}}
  local unit = p:values('OneTag', tq.String, {'tag'})
  local product = tq.product {item=A, tag=unit}
  local products = tq.one_of {product, product}
  local key = A.optional
  local total = A.amount:sum{by=key}
  local grouped = tq.result('Grouped facts', {{'key',total._1},{'total',total}})
  local groups = tq.one_of {grouped, grouped}
  local copied = p:derive {name='NewUnionFacts', metrics=A:select{'id','amount','optional'}}
  local independent = tq.one_of {A, copied}
  local cube_total = A.amount:sum{by=A.optional:cube()}
  local cube = tq.result('Cube facts',{{'key',cube_total._1},{'total',cube_total}})
  local cube_union = tq.one_of {cube,cube}
  local labels = p:derive {name='ParameterizedFacts',metrics={
    label=A.amount,salt=A.amount:parameter('identity_salt','Value used in the synthetic fact identity.'),
  }}
  local parameterized=tq.one_of{labels:select{'label'},labels:select{'label'}}
  local finite=tq.one_of{p:values('LettersAB',tq.String,{'a','b'}),p:values('LettersBC',tq.String,{'b','c'})}
  local empty_projection=tq.one_of{A:select{},A:select{}}
  return {project=p, tables={a=a,b=b}, rows={
    a={{id=1,amount=5,optional=false},{id=2,amount=5,optional=false},{id=3,amount=0}},
    b={{id=1,amount=5,optional=false}},
  }, bindings={identity_salt=7}, queries={
    overlap=overlapping:select{'id','amount','optional'},
    count=overlapping:count(), sum=overlapping.amount:sum(),
    projection=projected, projection_count=projected:count(),
    repeated=repeated:count(), nested=nested:count(),
    distinct=distinct:select{'id','amount'}, distinct_count=distinct:count(),
    conflict=conflict:select{'id','amount'}, conflict_count=conflict:count(),
    product_count=products:count(), groups=groups,
    independent_count=independent:count(), cube_count=cube_union:count(),
    parameter_count=parameterized:count(), finite_count=finite:count(), empty_projection=empty_projection:count(),
  }, expected={
    overlap={{1,5,false},{2,5,false},{3,0,null}}, count={{3}}, sum={{10}},
    projection={{5},{5},{0}}, projection_count={{3}}, repeated={{3}}, nested={{3}},
    distinct={{1,5},{2,5},{3,0},{1,5}}, distinct_count={{4}},
    conflict_count={{3}}, product_count={{3}}, groups={{false,10}},
    independent_count={{6}}, cube_count={{2}},
    parameter_count={{2}}, finite_count={{3}}, empty_projection={{3}},
  }, expected_errors={conflict='TypeQL one_of: conflicting metric values for one fact'}}
end
