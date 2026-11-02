"""Trace timer payloads precisely instead of scanning scalar closure storage."""
import json
from pathlib import Path
import subprocess
from compile_inputs import authenticate,load,sha
SOURCE='af4da188ec39e490c6bc69dd734073c084cc4cbae1121d57cc878ea9eb542e0d'
CAPTURE='    auto task = GC::create_function(vm.heap(), Function<void()>([this, handler = move(handler), timeout, arguments = move(arguments), repeat, id, initiating_script, previous_id, &vm, &realm]() {'

def patch(text):
    declaration=Path(__file__).with_name('TimerTaskState.inc').read_text()
    anchor='i32 WindowOrWorkerGlobalScopeMixin::run_timer_initialization_steps('
    if text.count(anchor)!=1 or text.count(CAPTURE)!=1:raise ValueError('unique timer initialization required')
    text=text.replace(anchor,declaration+'\n'+anchor)
    return text.replace(CAPTURE,'''    auto state = realm.heap().allocate<TimerTaskState>(move(handler), timeout, arguments, repeat == Repeat::Yes, id, initiating_script, previous_id);
    // The closure now contains only two live pointers, with no tagged/scalar
    // payload or inactive storage for conservative capture scanning to mistake.
    auto task = GC::create_function(vm.heap(), Function<void()>([this, state]() {
        auto& vm = this_impl().vm();
        auto& realm = relevant_realm(this_impl());
        auto const& handler = state->handler;
        auto timeout = state->timeout;
        GC::RootVector<JS::Value> arguments(vm.heap());
        static_cast<Vector<JS::Value>&>(arguments) = move(state->arguments);
        auto repeat = state->repeat ? Repeat::Yes : Repeat::No;
        auto id = state->id;
        auto initiating_script = state->initiating_script;
        auto previous_id = state->previous_id;''')

def compile_timers(database,output,arch,environment):
    row,flags,_=load(database,arch);authenticate(flags)
    heaps=[r for r in json.loads(Path(database).read_text()) if r['file'].endswith('/LibGC/Heap.cpp')]
    if len(heaps)!=1:raise ValueError('one engine source root required')
    source=Path(heaps[0]['file']).parent.parent/'LibWeb/HTML/WindowOrWorkerGlobalScope.cpp'
    if sha(source)!=SOURCE:raise ValueError('timer SDK source changed')
    generated=Path(output)/'WindowOrWorkerGlobalScope.cpp';generated.write_text(patch(source.read_text()))
    obj=Path(output)/'WindowOrWorkerGlobalScope.o'
    flags[flags.index('-c')+1]=str(generated);flags[flags.index('-o')+1]=str(obj)
    command=['ccache',*flags]
    (Path(output)/'WindowOrWorkerGlobalScope-command.json').write_text(json.dumps(command,indent=2)+'\n')
    subprocess.run(command,cwd=row['directory'],env=environment,check=True)
    return dict(source=sha(source),recipe=sha(__file__),state=sha(Path(__file__).with_name('TimerTaskState.inc')),generated=sha(generated),object=sha(obj))
