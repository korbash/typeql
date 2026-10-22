// The schema is the source of truth for Lua -> Rust -> browser responses.
import {readFileSync,writeFileSync} from 'node:fs';
const schemaPath=new URL('../../protocol/explorer.schema.json',import.meta.url);
const target=new URL('../shared/wire.generated.ts',import.meta.url);
type Schema={type?:string;const?:unknown;anyOf?:Schema[];$ref?:string;properties?:Record<string,Schema>;required?:string[];additionalProperties?:boolean|Schema;items?:Schema};
const schema=JSON.parse(readFileSync(schemaPath,'utf8')) as {$defs:Record<string,Schema>};
function type(node:Schema):string {
 if(node.$ref)return node.$ref.split('/').at(-1)!;
 if('const' in node)return JSON.stringify(node.const);
 if(node.anyOf)return '('+node.anyOf.map(type).join(' | ')+')';
 if(node.type==='string'||node.type==='number'||node.type==='boolean')return node.type;
 if(node.type==='null')return 'null';
 if(node.type==='array')return `Array<${type(node.items!)}>`;
 if(node.type==='object') {
  const fields=Object.entries(node.properties||{}).map(([name,child])=>`${JSON.stringify(name)}${node.required?.includes(name)?'':'?'}: ${type(child)}`);
  if(typeof node.additionalProperties==='object')fields.push(`[key: string]: ${type(node.additionalProperties)}`);
  return '{ '+fields.join('; ')+' }';
 }
 return 'unknown';
}
const output='// Generated from protocol/explorer.schema.json. Run node web/server/generate-contract.ts --write.\n'+Object.entries(schema.$defs).map(([name,node])=>`export type ${name} = ${type(node)};`).join('\n')+'\n';
if(process.argv.includes('--write'))writeFileSync(target,output);
else if(readFileSync(target,'utf8')!==output)throw new Error('Wire types are stale: node web/server/generate-contract.ts --write');
