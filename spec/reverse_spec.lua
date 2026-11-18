-- The 5.1 contract is exercised against saved cells and actual SQL rows by
-- app/tests/declarations_api.rs (h_* and d9_binding_runtime_*) and the C.6 unit.
-- Old automatic recovery/result/registry assertions are retired by the explicit
-- contract; retained native identity/inverse cases below belong to 5.4/5.2.
local expect = require("spec.native_support")
local tq = require("typeql")
local metric = require("typeql.metric")
local D=require("typeql.dimensions.core")


local function fixture()
  local project = tq.project { name = "reverse" }
  local User = project:dimension {
    name = "User",
    identity = tq.String,
    metrics = {
      email = tq.returns(tq.String),
      age = tq.returns(tq.Number),
    },
  }
  local Stored = project:derive {
    name = "StoredUser",
    metrics = {
      user_id = User.id,
      email_address = User.email,
      age = User.age,
      ingestion = tq.undefined(tq.String),
    },
  }:materialized_as { database = "TEST", table = "USERS" }
  return project, User, Stored
end


describe("Explicit model reverse bindings", function()
  it.skip("keeps a saved source proxy out of the plan cache","step 5: 5.4 retained native AST/source proxy cache identity; request-local binding SQL does not use that cache", function()
    local _, User = fixture()
    local ast=require('typeql.ast')
    local native=require('typeql.native')
    local state=metric.state(D.unwrap(User))
    local record=native.request{operation='catalog',method='metric_get',id=state.native_id}
    local plan=ast.plan(state.plan.id)
    local proxy=ast.source_from_id(record.source_id)
    expect.equal(proxy.id,plan.id)
    ast.register_plan(proxy)
    expect.equal(ast.plan(plan.id),plan)
    expect.equal(proxy.tag,plan.tag)
  end)








  it.skip("normalizes identity property navigation","step 5: 5.2 retained identity/inverse property navigation requires the owned inverse/relation kernel", function()
    local project, User = fixture()
    local Stored = project:derive {
      name = "Paths",
      metrics = { id = User.id, email = User.id.email, age = User.age },
    }:materialized_as { database = "TEST", table = "PATHS" }
    User:from(Stored)

    expect.contains(project:compile_sql(User), '"TEST"."PATHS"')
  end)






















  it.skip("exposes reverse methods through the dynamic editor interface","step 5: 5.4 retained dynamic Lua editor interface and native metric facade identity; saved dimension display is active", function()
    local _, User = fixture()
    local found = {}
    for _, item in ipairs(User:interface().common_functions) do
      found[item.name] = true
    end
    expect.truthy(found.from)
    expect.equal(metric.state(D.unwrap(User)).materialization, nil)
  end)
end)
