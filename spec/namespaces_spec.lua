local tq=require('typeql')
local symbolic=require('typeql.dimensions.core')
local expect=require('spec.support')
local fixture=require('spec.namespace_fixture')
local sources=require('spec.namespace_sources_fixture')
-- Imports belong to this definition file, including its test callbacks. Each
-- family uses distinct public names so the file has no accidental candidates.
tq.use('NamespaceFixtureCore', {prefix='fixture_'})
tq.use('NamespaceCompound', {prefix='compound_'})
tq.use('NamespaceLate', {prefix='late_'})
tq.use('NamespaceResolutionRaw', {prefix='raw_'})
tq.use('NamespaceResolutionCore', {prefix='core_'})
tq.use('NamespaceResolutionReport', {prefix='report_'})
tq.use('NamespaceResolutionReport', {only={'value'},rename={value='conflicting_value'}})
tq.use('NamespaceResolutionCore', {only={'value'},rename={value='conflicting_value'}})
describe('Namespaces',function()
  it('retains shared type origins and rejects repeated factory exports',function()
    local left,right=tq.namespace('NamespaceOriginLeft'),tq.namespace('NamespaceOriginRight')
    local function bind_left() left.Code=tq.String end
    local function bind_right() right.Code=tq.String end
    local function build(reverse)
      if reverse then bind_right();bind_left() else bind_left();bind_right() end
      expect.truthy(symbolic.sets.is(tq.namespace('NamespaceOriginLeft').Code))
      expect.truthy(symbolic.sets.is(tq.namespace('NamespaceOriginRight').Code))
    end
    build(false)
    expect.raises_exact('duplicate export NamespaceOriginRight.Code',function() build(true) end)
    right.OtherCode=right.Code
  end)
  -- Table columns are not metrics and belong to no namespace
  -- (reverse-sources.md «Таблица»); source.columns was removed.

  it('creates stable global namespaces and validates names and values',function()
    local core=tq.namespace('NamespaceValidation')
    expect.truthy(rawequal(core,tq.namespace('NamespaceValidation')))
    expect.truthy(rawequal(core,tq.namespace('NamespaceValidation')))
    for _,invalid in ipairs{false,1,{}} do
      expect.raises_exact('namespace name must be a non-empty string',function() tq.namespace(invalid) end)
    end
    expect.raises_exact('namespace name must be a non-empty string',function() tq.namespace(nil) end)
    expect.raises_exact('namespace name must be a non-empty string',function() tq.namespace('') end)
    expect.raises_exact('namespace name must be a non-empty string',function() tq.namespace('bad\0name') end)
    expect.raises_exact('export name must be an identifier',function() core['bad.name']=tq.Number end)
    expect.raises_exact('export name must be an identifier',function() core[1]=tq.Number end)
    expect.raises_exact('export name must be an identifier',function() core[{}]=tq.Number end)
    expect.raises_exact('export name must be an identifier',function() core['']=tq.Number end)
    for _,invalid in ipairs{false,1,'value',{},core} do
      expect.raises_exact('namespace exports must be dimensions, metrics or functions',function() core.invalid=invalid end)
    end
    expect.raises_exact('namespace exports must be dimensions, metrics or functions',function() core.missing=nil end)
    core.Number=tq.Number
    local dynamic='Text';core[dynamic]=tq.String
    expect.truthy(symbolic.sets.is(tq.namespace('NamespaceValidation').Number))
    expect.truthy(symbolic.sets.is(tq.namespace('NamespaceValidation').Text))
    expect.equal(select('#',tq.namespace('NamespaceValidation').Text),1)
  end)
  it('publishes logical dimensions and metrics to the catalog and imports',function()
    local raw=tq.namespace('NamespaceFixtureRaw')
    local core=tq.namespace('NamespaceFixtureCore')
    sources.declare(raw)
    fixture.declare(raw,core)
    expect.truthy(symbolic.sets.is(tq.namespace('NamespaceFixtureCore').Items))
    expect.truthy(symbolic.is_expr(raw.Items:with_namespace(core).double))
    expect.truthy(symbolic.is_expr(raw.Items.fixture_double))
  end)
  it('publishes compound-domain metrics independently of a row owner',function()
    local ns=tq.namespace('NamespaceCompound')
    ns.Items=tq.dimension{key = tq.Integer};ns.Archive=tq.dimension{key = tq.Integer};ns.Other=tq.dimension{key = tq.Integer}
    ns.Domain=ns.Items | ns.Archive
    ns.Domain:with_namespace(ns).amount=7
    expect.truthy(symbolic.is_expr(ns.Items.compound_amount))
    expect.truthy(symbolic.is_expr(ns.Archive.compound_amount))
    expect.raises_exact('metric compound_amount is not applicable to receiver domain',function() return ns.Other.compound_amount end)
  end)
  it('shares registration with export and preserves the original binding',function()
    local ns=tq.namespace('NamespaceReplacement')
    ns.Value=tq.Number
    local function duplicate(value)
      expect.raises_exact('duplicate export NamespaceReplacement.Value',function() ns.Value=value end)
      expect.truthy(symbolic.sets.is(ns.Value))
    end
    local memoized=tq.Number
    local function factory(key) ns[key]=memoized end
    expect.raises_exact('duplicate export NamespaceReplacement.Value',function() factory('Value') end)
    factory('OtherValue')
    expect.truthy(symbolic.sets.is(ns.OtherValue))
    duplicate(tq.Number);duplicate(tq.String);duplicate(nil);duplicate(function() return true end)
    local action=function() return true end
    ns.Action=action
    expect.raises_exact('duplicate export NamespaceReplacement.Action',function() ns.Action=action end)
    expect.truthy(rawequal(ns.Action,action))
    expect.raises_exact('duplicate export NamespaceReplacement.Action',function() ns.Action=tq.Number end)
    expect.raises_exact('duplicate export NamespaceReplacement.Action',function() ns.Action=function() return false end end)
    expect.truthy(rawequal(ns.Action,action))
    -- A named base declaration admits one exact publication.
    ns.Row=tq.dimension{key = tq.Integer}
    local Row=ns.Row:with_namespace(ns)
    Row:declare('amount',tq.Number)
    local amount=Row.amount
    expect.raises_exact('duplicate export NamespaceReplacement.amount',function() Row.amount=amount end)
    Row.amount_alias=amount
  end)
  it('refreshes file imports and receiver lookup after direct registration',function()
    local ns=tq.namespace('NamespaceLate')
    ns.Row=tq.dimension{key = tq.Integer}
    local Row=tq.namespace('NamespaceLate').Row
    expect.raises_exact('no metric double',function() return Row:with_namespace(ns).double end)
    expect.raises_exact('no metric late_double',function() return Row.late_double end)
    Row:with_namespace(ns):declare('amount',tq.Number)
    Row:with_namespace(ns).double=Row.late_amount*2
    expect.truthy(symbolic.is_expr(Row.late_double))
  end)
  it('requires explicit reexports and resolves equal-domain conflicts by renamed file imports',function()
    local raw=tq.namespace('NamespaceResolutionRaw')
    local core=tq.namespace('NamespaceResolutionCore')
    local report=tq.namespace('NamespaceResolutionReport')
    raw.Row=tq.dimension{key = tq.Integer}
    local Row=raw.Row
    Row:with_namespace(raw):declare('value',tq.Number)
    Row:with_namespace(core):declare('value',tq.String)
    report:include(tq.namespace('NamespaceResolutionRaw'):only{'value'})
    Row:with_namespace(report).inherited=Row:with_namespace(raw).value
    -- A reexport does not acquire priority over another equal-domain candidate.
    expect.raises_exact('ambiguous metric conflicting_value',function() return Row.conflicting_value end)
  end)
end)
