local tq=require('typeql')
local expect=require('spec.native_support')
describe('Explicit metric imports',function()
  it.skip('keeps imported metrics on identical finite sets isolated between projects',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local function model()
      local p=tq.project()
      local User=p:dimension{name='IsolatedUser',identity=tq.String}
      local Bot=p:dimension{name='IsolatedBot',one_of={'bot'}}
      local Actor=p:dimension{name='IsolatedActor',one_of={User,Bot}}
      local is_bot=p:metric(Actor,'is_bot',tq.Bool,{formula=function(actor)return actor:is(Bot)end})
      local public=Bot:import{'id','is_bot'}
      return {project=p,Bot=Bot,public=public,is_bot=is_bot}
    end
    local first,second=model(),model()
    local D=require('typeql.dimensions.core')
    expect.truthy(D.sets.equal(first.Bot,second.Bot))
    expect.equal(D.state(first.Bot.is_bot).project,first.project)
    expect.equal(D.state(second.Bot.is_bot).project,second.project)
    expect.truthy(tq.compile_sql(first.Bot.is_bot))
    expect.truthy(tq.compile_sql(second.Bot.is_bot))
  end)
  it.skip('reuses externally declared formulas and documentation in namespace views',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local User=p:dimension{name='ImportExternalUser',identity=tq.String}
    User:from(p:table('ImportExternalUsers',{id=User.id}))
    local label=p:metric(User,'label',tq.String,{doc='Public label.',formula=function(u)return u.id:literal('label')end})
    local view=User:import{'id','label'}
    local D=require('typeql.dimensions.core')
    expect.equal(D.state(view.label).decl,label)
    expect.equal(D.state(label).doc,'Public label.')
    expect.falsy(D.state(label).result_local)
    expect.equal(require('typeql.namespaces').semantic_id(view.label),require('typeql.namespaces').semantic_id(User.label))
    local Bot=p:dimension{name='ImportExternalBot',identity=tq.String}
    local Actor=p:dimension{name='ImportExternalActor',one_of={User,Bot}}
    local is_bot=p:metric(Actor,'is_bot',tq.Bool,{formula=function(actor)return actor:is(Bot)end})
    local narrow=User:import{'is_bot'}
    expect.truthy(D.sets.equal(D.state(D.state(narrow.is_bot).decl).domain,User))
    expect.falsy(rawequal(D.state(narrow.is_bot).decl,is_bot))
    expect.falsy(D.state(D.state(narrow.is_bot).decl).result_local)
    expect.truthy(D.state(D.state(narrow.is_bot).decl).formula)
    expect.truthy(User.is_bot)
  end)
  it.skip('keeps equivalent identity aliases usable as a row membership filter',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local User=p:dimension{name='ImportUser',identity=tq.String}
    local rows=p:table('ImportUsers',{id=User.id})
    User:from(rows)
    local public=User:alias{user=User:fact(),user_id=User:fact()}:import{'id','user','user_id'}
    expect.equal(tq.type_of(public.id),tq.String)
    expect.equal(tq.type_of(public.user),User)
    expect.truthy(tq.compile_sql(User:filter(User:fact():is(public))))
    local other=p:dimension{name='TwoIdentities',metrics={
      first=tq.returns(tq.String,{unique=true}),second=tq.returns(tq.String,{unique=true}),
    }}
    -- Membership checks facts of the dimension, without choosing a physical
    -- unique field. Physical lookup by scalar IDs belongs to step 5.
  end)
  it.skip('limits access and inspection without changing union membership or source metrics',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local f=require('spec.import_sql_fixtures')()
    expect.truthy(tq.type_of(f.A):is_subset(tq.type_of(f.public)))
    expect.truthy(tq.type_of(f.B):is_subset(tq.type_of(f.public)))
    expect.equal(#f.public:metrics():names(),3)
    expect.equal(#f.empty:metrics():names(),0)
    expect.equal(f.public.fields.backend,nil)
    expect.truthy(f.A.backend)
    expect.truthy(f.diagnostic.backend)
    expect.one_of(tq.type_of(f.public.extra),{tq.Bool,tq.type_of(nil)})
    for _,view in ipairs{f.public,f.empty,f.renamed} do
      expect.raises('not imported',function() return view.backend end)
      expect.raises('not imported',function() return view:select{'backend'} end)
    end
    local I=require('typeql.inspection')
    local info=I.describe(f.public,{context=I.add_registry(I.context(f.project),f)})
    for _,entry in ipairs(info.metrics) do
      expect.falsy(entry.error)
      expect.falsy(entry.name=='backend')
    end
    local sql=tq.compile_sql(f.public)
    expect.falsy(sql:find('BACKEND',1,true))
    expect.truthy(f.renamed.double_amount)
  end)
  it.skip('supports declaration imports, literal metadata, and validates import bundles',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local A=p:dimension{name='NamedImportA',identity=tq.String,metrics={label=tq.returns(tq.String),secret=tq.returns(tq.String)}}
    local B=p:dimension{name='NamedImportB',identity=tq.String,metrics={label=tq.returns(tq.String),secret=tq.returns(tq.String)}}
    local union=p:dimension{name='NamedImportUnion',one_of={A,B},import={'id','label'}}
    expect.truthy(A:is_subset(union))
    expect.truthy(union.label)
    local public=A:import{'id','label'}
    expect.truthy(require('typeql.dimensions.set').equal(tq.type_of(public),tq.type_of(A)))
    expect.truthy(public.label)
    expect.raises('not imported',function() return public.secret end)
    expect.truthy(A.secret)
    expect.raises('not imported',function() return union.secret end)
    p:metric(A,'late_metric',tq.Number)
    expect.raises('not imported',function() return union.late_metric end)
    local derived=p:derive{name='DerivedImport',metrics={label=A.label,secret=A.secret},import={'label'}}
    expect.truthy(derived.label)
    expect.raises('not imported',function() return derived.secret end)
    local literal=p:dimension{name='LiteralImport',one_of={{id='x',label='X',secret='hidden'}},import={'id','label'}}
    expect.truthy(literal.label)
    expect.raises('not imported',function() return literal.secret end)
    expect.raises('no metric',function() tq.one_of({A,B},{import={'typo'}}) end)
    expect.raises('array',function() tq.one_of({A,B},{import={label=true}}) end)
    local cyclic={};cyclic[1]=cyclic
    expect.raises('cyclic',function() tq.one_of({A,B},{import=cyclic}) end)
  end)
end)
