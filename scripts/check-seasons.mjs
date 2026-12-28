import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import ts from 'typescript';
const source = readFileSync(new URL('../src/utils/seasons.ts', import.meta.url), 'utf8');
const js = ts.transpileModule(source, {compilerOptions:{module:ts.ModuleKind.ESNext}}).outputText;
const {seasonFor,readSeason,modes} = await import('data:text/javascript,'+encodeURIComponent(js));
assert.deepEqual(Array.from({length:12},(_,i)=>seasonFor(i)),
  'winter winter spring spring spring summer summer summer autumn autumn autumn winter'.split(' '));
for (const mode of modes) assert.equal(readSeason(mode),mode);
for (const invalid of [null,'','invalid','Winter']) assert.equal(readSeason(invalid),'auto');
console.log('Seasons: 12 months, six preferences and fallback passed');
