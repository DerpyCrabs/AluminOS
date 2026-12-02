// Adapted from DerpEcosystem panel/file-chooser.tsx (7d87718), local filesystem mode.
import {sessionRequest} from "./session";
import { modelOwner, mount, view } from "effectweb";
import Folder from "@effectweb/lucide/icons/folder";
import File from "@effectweb/lucide/icons/file";
import Up from "@effectweb/lucide/icons/arrow-up";

type Choice = [string,string,[string,string][],string];
type Spec = {
  title:string; app:string; mode:"open"|"save"|"many"|"reveal"; selected?:string; accept:string; folder:string; name:string;
  multiple:boolean; directory:boolean; filters:[string,unknown[]][]; filter:number; choices:Choice[];
};
type Entry = {label:string;uri:string;directory:boolean};
type Listing = {folder:string;path:string;parent:string|null;entries:Entry[];next:number|null};
type Model = Listing & {places:{uri:string;label:string}[];filter:number; hidden:boolean; selected:string[]; filename:string; address:string; search:string; newFolder:string; error:string; replace:boolean; busy:boolean};

export function fileChooser(spec:Spec, params:URLSearchParams) {
  document.title=spec.title;
  const owner=modelOwner<Model>({folder:spec.folder,places:[],path:"",address:"",search:"",newFolder:"",parent:null,entries:[],next:null,filter:spec.filter,
    hidden:spec.selected?.split("/").at(-1)?.startsWith(".") ?? false,selected:[],filename:spec.name,error:"",replace:false,busy:false});
  const answers=new Map(spec.choices.map(([id,,options,initial])=>[id,initial || options[0]?.[0] || "false"]));
  const dialog=params.get("viewId");
  let serial=0;
  async function action(body:object) {
    return sessionRequest("action",body);
  }
  async function browse(folder:string,offset=0,highlight?:string) {
    const version=++serial, m=owner.read();
    owner.patch({busy:true,error:"",replace:false});
    try {
      const page = (start:number) => action({fileList:{dialog,folder,offset:start,search:m.search,hidden:m.hidden,filter:m.filter}}) as Promise<Listing>;
      let result = await page(offset);
      while (highlight && result.next !== null && !result.entries.some(entry => entry.uri === highlight)) {
        if (version !== serial) return;
        result = await page(result.next);
      }
      if (version!==serial) return;
      const found = highlight && result.entries.some(entry => entry.uri === highlight);
      owner.patch({...result,address:result.path,entries:offset?[...m.entries,...result.entries]:result.entries,
        selected:found?[highlight!]:offset?m.selected:[],busy:false,
        error:highlight && !found?"The downloaded file is no longer in this folder.":""});
      if (found) requestAnimationFrame(() => {
        if (version === serial) document.querySelector('.file-entry button[aria-pressed="true"]')?.scrollIntoView({block:"nearest"});
      });
    } catch(e){if(version===serial)owner.patch({error:String(e),busy:false});}
  }
  async function createFolder() {
    const m = owner.read();
    if (m.busy || !m.newFolder) return;
    owner.patch({busy:true,error:""});
    try {
      const folder = await action({fileList:{dialog,folder:m.folder,mkdir:m.newFolder}}) as string;
      owner.patch({search:"",newFolder:""});
      await browse(folder);
    } catch (error) { owner.patch({busy:false,error:String(error)}); }
  }
  async function decide(choice:object|null) {
    try {await action({permission:dialog,choice});}catch(e){owner.patch({error:String(e),busy:false});}
  }
  async function accept(){
    const m=owner.read();
    if(m.busy || spec.mode==="reveal")return;
    owner.patch({busy:true,error:""});
    try {
      if(spec.mode==="save" && !m.replace){
        const exists=await action({fileList:{dialog,folder:m.folder,checkName:m.filename}});
        if(exists){owner.patch({replace:true,busy:false});return;}
      }
      await decide({folder:m.folder,files:m.selected,name:m.filename,replace:m.replace,choices:[...answers],filter:m.filter});
    } catch(e){owner.patch({error:String(e),busy:false});}
  }
  function select(entry:Entry,m:Model) {
    if(entry.directory && !spec.directory){void browse(entry.uri);return;}
    if(spec.mode==="save"){owner.patch({filename:entry.label,replace:false});return;}
    const selected=spec.multiple ? m.selected.includes(entry.uri)?m.selected.filter(v=>v!==entry.uri):[...m.selected,entry.uri] : [entry.uri];
    owner.patch({selected});
  }
  mount(document.querySelector("main")!,view<Model>(m=>
    <section class="permission file-chooser" role="dialog" aria-modal="true" aria-label={spec.title}>
      <h2>{spec.title || spec.accept}</h2>
      {m.places.length>0 && <label>Places<select value="" onChange={(e:Event)=>{
        const folder=(e.target as HTMLSelectElement).value;
        if(folder){owner.patch({search:""});void browse(folder);}
      }}><option value="">Choose a location</option>{m.places.map(place=>
        <option value={place.uri}>{place.label}</option>)}</select></label>}
      <form onSubmit={(e:Event)=>{e.preventDefault();void browse(m.address);}}>
        <button type="button" class="pref-button" aria-label="Parent folder" disabled={!m.parent} onClick={()=>{ m.parent && void browse(m.parent); }}><Up size={16}/></button>
        <input aria-label="Location" value={m.address} onInput={(e:Event)=>owner.patch({address:(e.target as HTMLInputElement).value})}/>
        <button class="pref-button">Go</button>
      </form>
      <form onSubmit={(e:Event)=>{e.preventDefault();void browse(m.folder);}}>
        <input aria-label="Search current folder" placeholder="Search current folder" value={m.search}
          onInput={(e:Event)=>owner.patch({search:(e.target as HTMLInputElement).value})}/>
        <button class="pref-button">Search</button>
      </form>
      <form onSubmit={(e:Event)=>{e.preventDefault();void createFolder();}}>
        <input aria-label="New folder name" placeholder="New folder name" value={m.newFolder}
          onInput={(e:Event)=>owner.patch({newFolder:(e.target as HTMLInputElement).value})}/>
        <button class="pref-button" disabled={m.busy || !m.newFolder}>Create folder</button>
      </form>
      <div class="file-entries" aria-label="Files">
        {m.entries.map(entry=><div class="file-entry">
          <button title={entry.label} aria-pressed={m.selected.includes(entry.uri)} onClick={()=>select(entry,m)}
            onDblClick={()=>{
              if(entry.directory){void browse(entry.uri);return;}
              if(spec.mode==="open" || spec.mode==="many"){owner.patch({selected:[entry.uri]});void accept();}
            }}>
            {entry.directory?<Folder size={16}/>:<File size={16}/>}<span>{entry.label}</span>
          </button>
          {entry.directory && spec.directory && <button class="pref-button" title={"Open "+entry.label} onClick={()=>void browse(entry.uri)}>Open folder</button>}
        </div>)}
        {m.next!=null && <button class="pref-button" onClick={()=>void browse(m.folder,m.next!)}>More files</button>}
      </div>
      <div class="file-options">
        <label><input type="checkbox" checked={m.hidden} onChange={(e:Event)=>{
          owner.patch({hidden:(e.target as HTMLInputElement).checked});void browse(m.folder);
        }}/>Show hidden files</label>
        {spec.filters.length>0 && <label>File type<select value={String(m.filter)} onChange={(e:Event)=>{
          owner.patch({filter:Number((e.target as HTMLSelectElement).value)});void browse(m.folder);
        }}>{spec.filters.map(([label],i)=><option value={String(i)}>{label}</option>)}</select></label>}
        {spec.choices.map(([id,label,options])=><label>{label}{options.length?
          <select onChange={(e:Event)=>{ answers.set(id,(e.target as HTMLSelectElement).value); }}>{options.map(([key,text])=>
            <option value={key} selected={key===answers.get(id)}>{text}</option>)}</select>:
          <input type="checkbox" checked={answers.get(id)==="true"} onChange={(e:Event)=>{ answers.set(id,String((e.target as HTMLInputElement).checked)); }}/>}</label>)}
      </div>
      {spec.mode==="save" && <label>File name<input value={m.filename} onInput={(e:Event)=>owner.patch({filename:(e.target as HTMLInputElement).value,replace:false})}/></label>}
      {m.replace && <p role="alert">Replace {m.filename}?</p>}
      {m.error && <p role="alert">{m.error}</p>}
      <footer><button class="pref-button" onClick={()=>void decide(null)}>{spec.mode==="reveal"?"Close":"Cancel"}</button>
        {spec.mode!=="reveal" && <button class="pref-button primary" disabled={m.busy || (spec.mode==="save"?!m.filename:!spec.directory && !m.selected.length)}
          onClick={()=>void accept()}>{m.replace?"Replace":spec.accept}</button>}
      </footer>
    </section>),owner.source);
  document.addEventListener("keydown",e=>{
    if(e.key==="Escape"){e.preventDefault();void decide(null);}
    if(e.ctrlKey && e.key.toLowerCase()==="l"){
      e.preventDefault();const field=document.querySelector<HTMLInputElement>('[aria-label="Location"]');field?.focus();field?.select();
    }
  });
  void action({fileList:{dialog,folder:spec.folder,places:true}})
    .then(places=>owner.patch({places:places as Model["places"]})).catch(()=>{});
  void browse(spec.folder,0,spec.selected);
}
