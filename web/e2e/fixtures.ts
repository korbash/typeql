export {test,expect} from '@playwright/test';
export type {Page,Route,Request} from '@playwright/test';
export type {Locator} from '@playwright/test';

export function expressionUrl(id:string):string { return '/e/'+Buffer.from(JSON.stringify({uri:'file:///fixtures/'+id+'.lua',position:{line:0,character:0},anchor:'0000000000000000'})).toString('hex'); }
