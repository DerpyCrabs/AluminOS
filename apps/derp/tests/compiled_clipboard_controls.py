#!/usr/bin/env python3
"""Actual compiled-bundle ABI controls. Never boot/rebuild/mutate frozen inputs."""
import argparse,hashlib,json,os,shutil,subprocess
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def sha(path):return hashlib.sha256(Path(path).read_bytes()).hexdigest()
def main():
    p=argparse.ArgumentParser();p.add_argument('inputs',type=Path);p.add_argument('output',type=Path);p.add_argument('--bun',type=Path,required=True);a=p.parse_args()
    base=a.inputs.resolve();out=a.output.resolve();bun=a.bun.resolve()
    if os.uname().machine!='aarch64' or out.exists() or not all(path.is_relative_to(ROOT/'artifacts') for path in (base,out,bun)):raise ValueError('fresh owned allocated ARM artifacts required')
    out.mkdir(parents=True);fresh=base/'fresh';perf=base/'perf';checker=ROOT/'apps/derp/tests/compiled_clipboard_abi.ts'
    dependencies=fresh/'source';paste=dependencies/'src/desktop/aluminos-native-paste.ts';bridge=perf/'source/personality/derp-desktop/Bindings.cpp';kernel=perf/'kernel';image=perf/'target/memory05/build-reserve/image.json';sources=perf/'source-manifest.json'
    def run(name,assets,manifest,kind='build',bridge_source=bridge,kernel_image=image,source_manifest=sources,expected='compatible'):
        output=out/(name+'.json');log=out/(name+'.log');argv=[str(bun),str(checker),str(dependencies),str(assets),str(manifest),kind,str(paste),str(bridge_source),str(kernel),str(kernel_image),str(source_manifest),str(output)]
        with log.open('wb') as stream:process=subprocess.run(argv,cwd=ROOT,stdout=stream,stderr=subprocess.STDOUT,timeout=30)
        result=json.loads(output.read_text()) if output.exists() else None
        if expected=='compatible':assert process.returncode==0 and result and result['compatible_static'],(name,log.read_text())
        elif expected=='abi':assert process.returncode==1 and result and not result['compatible_static'],(name,log.read_text())
        else:assert process.returncode!=0 and result is None and expected in log.read_text(),(name,log.read_text())
        return {'actual_exit':process.returncode,'expected':expected,'certificate':str(output) if result else None,'log_sha256':sha(log)},result
    results={};results['fresh'],positive=run('fresh',dependencies/'dist/client',fresh/'frontend-compatibility-provenance.json')
    results['memory05'],old=run('memory05',perf/'target/memory05-stage01/fixture-reserve/dist/client',perf/'target/memory05-stage01/fixture-reserve/inputs.json','fixture',expected='abi')
    assert old['asset_count']==66 and old['served_asset_count']==67 and old['legacy_native_paste_unavailable']
    assert old['compiled_calls'].get('readFileClipboard',0)==old['compiled_calls'].get('completeFileClipboard',0)==0
    assert old['compiled_legacy_paste_functions'] and all(old['kernel_method_strings_linked'].values())
    adapter=positive['compiled_adapters'][0];asset=adapter['file'];fragment=adapter['source_fragment']
    for name in ('missing_read','missing_complete','wrong_job_route','unused_adapter','wrong_hash','missing_asset','extra_asset','symlink_asset'):
        case=out/name;case.mkdir();assets=case/'client';shutil.copytree(dependencies/'dist/client',assets);manifest=json.loads((fresh/'frontend-compatibility-provenance.json').read_text());target=assets/asset;source=target.read_text()
        assert source.count(fragment)==1
        expected='abi';rehash=False
        if name=='missing_read':source=source.replace(fragment,fragment.replace('.readFileClipboard','.staleReadClipboard')+';"readFileClipboard";/* readFileClipboard() */',1);rehash=True
        elif name=='missing_complete':source=source.replace(fragment,fragment.replace('.completeFileClipboard','.staleCompleteClipboard')+';"completeFileClipboard";',1);rehash=True
        elif name=='wrong_job_route':source=source.replace(fragment,fragment.replace('/api/file-jobs','/api/not-file-jobs'),1);rehash=True
        elif name=='unused_adapter':
            source=source.replace(fragment,fragment.replace('.readFileClipboard','.staleReadClipboard'),1)+'\nfunction __abi_unused(b,d){if(!b.readFileClipboard||!b.completeFileClipboard)return b.paste(d);b.hasFileClipboard();b.readFileClipboard();b.completeFileClipboard("1",true);fetch("/api/file-jobs");fetch("/api/file-jobs/");}\n';rehash=True
        elif name=='wrong_hash':source+='\n/* changed bytes */';expected='asset hash differs'
        elif name=='missing_asset':target.unlink();expected='asset set differs'
        elif name=='extra_asset':(assets/'assets/abi-extra.js').write_text('export const extra=1');expected='asset set differs'
        elif name=='symlink_asset':target.unlink();target.symlink_to(dependencies/'dist/client'/asset);expected='linked asset rejected'
        if name not in ('missing_asset','extra_asset','symlink_asset'):target.write_text(source)
        if rehash:manifest['assets']['dist/client/'+asset]=sha(target)
        manifest_path=case/'manifest.json';manifest_path.write_text(json.dumps(manifest,indent=2)+'\n');results[name],_=run(name,assets,manifest_path,expected=expected)
    changed_image=json.loads(image.read_text());changed_image['kernel_sha256']='0'*64;wrong=out/'wrong-image.json';wrong.write_text(json.dumps(changed_image));results['wrong_kernel'],_=run('wrong_kernel',dependencies/'dist/client',fresh/'frontend-compatibility-provenance.json',kernel_image=wrong,expected='kernel bytes differ')
    changed_bridge=out/'wrong-bridge.cpp';text=bridge.read_text();assert '{"readFileClipboard"sv,0,file_clipboard}' in text;changed_bridge.write_text(text.replace('{"readFileClipboard"sv,0,file_clipboard}','{"readFileClipboard"sv,1,file_clipboard}'))
    changed_sources=json.loads(sources.read_text());changed_sources['files']['personality/derp-desktop/Bindings.cpp']=sha(changed_bridge);source_path=out/'wrong-source-manifest.json';source_path.write_text(json.dumps(changed_sources));changed_image=json.loads(image.read_text());changed_image['source_manifest_sha256']=sha(source_path);image_path=out/'wrong-arity-image.json';image_path.write_text(json.dumps(changed_image));results['wrong_arity'],_=run('wrong_arity',dependencies/'dist/client',fresh/'frontend-compatibility-provenance.json',bridge_source=changed_bridge,kernel_image=image_path,source_manifest=source_path,expected='abi')
    unavailable=out/'unavailable-read.cpp';unavailable.write_text(bridge.read_text().replace('{"readFileClipboard"sv,0,file_clipboard}','{"readFileClipboard"sv,0,unavailable}'))
    bad_sources=json.loads(sources.read_text());bad_sources['files']['personality/derp-desktop/Bindings.cpp']=sha(unavailable);bad_source=out/'unavailable-source.json';bad_source.write_text(json.dumps(bad_sources));bad_image=json.loads(image.read_text());bad_image['source_manifest_sha256']=sha(bad_source);bad_image_path=out/'unavailable-image.json';bad_image_path.write_text(json.dumps(bad_image));results['unavailable_read'],_=run('unavailable_read',dependencies/'dist/client',fresh/'frontend-compatibility-provenance.json',bridge_source=unavailable,kernel_image=bad_image_path,source_manifest=bad_source,expected='abi')
    record={'passed':True,'controls':results,'checker_sha256':sha(checker),'driver_sha256':sha(__file__),'fresh_compatible_static':True,'frozen_memory05_compatible_static':False,'runtime_clipboard_qualified':False,'guest':False}
    (out/'result.json').write_text(json.dumps(record,indent=2)+'\n');print(json.dumps({key:value for key,value in record.items() if key!='controls'}|{'cases':len(results)}))
if __name__=='__main__':main()
