-- Invoked by the SDK executable; all paths are resolved before Lua starts.
local library = assert(os.getenv('TYPEQL_LIBRARY_ROOT'), 'use typeql --run SCRIPT')
local project = assert(os.getenv('TYPEQL_ROOT'))
package.path = table.concat({library..'/lua/?.lua',library..'/lua/?/init.lua',
  project..'/lua/?.lua',project..'/lua/?/init.lua',project..'/?.lua',project..'/?/init.lua',library..'/?.lua',package.path},';')
local script = assert(arg[1], 'usage: typeql --run SCRIPT [ARGS]')
table.remove(arg, 1)
arg[0] = script
require('typeql.native').command(assert(loadfile(script)))
