import test from 'node:test';
import assert from 'node:assert/strict';
import {normalize_caret_sequence_spacing as format} from '../src/caret-sequences.mjs';
import {normalize_verified_caret_sequences} from '../src/verified-caret-sequences.mjs';
import {execFileSync} from 'node:child_process';
import {mkdtemp,readFile,writeFile,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';

const cases = [
  ['^?42;', '^? 42;'],
  ['^? 42;', '^? 42;'],
  ['^?=[1,42] x;', '^?=[1,42] x;'],
  ['^?=42 x;', '^?=42 x;'],
  ['return?42;', 'return? 42;'],
  ['return?=[true,false] x;', 'return?=[true,false] x;'],
  ['return?=42 x;', 'return?=42 x;'],
  ['^ ? 42;', '^ ? 42;'],
  ['^? =42 x;', '^? =42 x;'],
  ['return ? 42;', 'return ? 42;'],
  ['^/* comment */? 42;', '^/* comment */? 42;'],
  ['^?/* comment */42;', '^?/* comment */42;'],
  ['const x = " ^?=42 return? "; ^?42; ^1;', 'const x = " ^?=42 return? "; ^? 42; ^ 1;'],
  ['/* ^? /* return? */ ^?= */ ^?42;', '/* ^? /* return? */ ^?= */ ^? 42;'],
  ['const x = a^^b; ^? x;', 'const x = a^^b; ^? x;'],
  ['const x = opt?; ^?x;', 'const x = opt?; ^? x;'],
  ['const x = obj.return?(); ^?42;', 'const x = obj.return?(); ^? 42;'],
  ['const x = pkg::return?(); ^?42;', 'const x = pkg::return?(); ^? 42;'],
  ['const x = myreturn?(); ^?42;', 'const x = myreturn?(); ^? 42;'],
  ['const x = 1; ^?; ^42;', 'const x = 1; ^?; ^ 42;'],
  ['const x = ^?42; ^42;', 'const x = ^?42; ^ 42;'],
  ['const x = `^?42`; ^42;', 'const x = `^?42`; ^42;'],
];
for (const [body, expected] of cases) test('preserve '+body,()=>{
  const input='pub fnc main(): int { '+body+' }';
  const want='pub fnc main(): int { '+expected+' }';
  assert.equal(format(input),want);
  assert.equal(format(want),want);
});
test('real compiler verifies formatted conditional-return guests', {skip:!process.env.ATTOC}, async()=>{
  const exe=resolve(process.env.ATTOC);
  const compile=async(source)=>{
    const dir=await mkdtemp(join(tmpdir(),'atto-conditional-format-'));
    try {
      const file=join(dir,'main.atto'),out=join(dir,'out.wasm');
      await writeFile(file,source);
      execFileSync(exe,[file,'-o',out],{timeout:15000,stdio:'pipe'});
      return await readFile(out);
    } finally {await rm(dir,{recursive:true,force:true});}
  };
  for(const body of ['^?0; ^?42; return 1;', 'return?0; return?42; return 1;', '^?=[1,42] 42; return 1;', 'return?=42 42; return 1;']){
    const source='pub fnc main(): int { '+body+' }';
    const result=await normalize_verified_caret_sequences(source,compile);
    assert.equal(result.guest_sha256_same,true);
    assert.equal(result.changed,!body.includes('?='));
    assert.equal(format(result.formatted),result.formatted);
    const {instance}=await WebAssembly.instantiate(await compile(result.formatted),{atto:{
      print_i64(){throw Error('unexpected output')},print_str(){throw Error('unexpected output')},
      print_bool(){throw Error('unexpected output')},print_newline(){throw Error('unexpected output')}
    }});
    assert.equal(instance.exports.main(),42n);
  }
});
