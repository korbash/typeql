local expect = require("spec.support")
describe("LuaRocks package", function()
  it("includes every runtime module under its loadable name", function()
    local spec = {}
    assert(loadfile("typeql-scm-1.rockspec", "t", spec))()
    local packaged = {}
    for name, path in pairs(spec.build.install.lua) do
      local source = assert(io.open(path, "rb"), "missing packaged source " .. path)
      source:close()
      packaged[path] = name
    end
    -- app/tests/packaging.rs independently enumerates the source tree with
    -- std::fs, so completeness does not depend on Unix find or Windows dir.
    for path in pairs(packaged) do
      local name = path:gsub("^lua/", ""):gsub("/init%.lua$", ""):gsub("%.lua$", ""):gsub("/", ".")
      expect.equal(packaged[path], name, "runtime module is absent or misnamed in rockspec: " .. path)
    end
    expect.equal(spec.build.install.lib["typeql._native"],"lua/typeql/_native.so")
    expect.equal(spec.build.build_command,"cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- native")
    expect.equal(spec.build.platforms.windows.install.lib['typeql._native'],'lua/typeql/_native.dll')
  end)
end)
