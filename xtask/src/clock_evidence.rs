//! Pure JSON entry point for the existing Rust clock predicates; no guest launch.
use std::time::Duration;
use serde_json::{Value,json};
use crate::x86_wall_clock::{self,Observation};
fn number(v:&Value,key:&str)->Result<u64,String>{v.get(key).and_then(Value::as_u64).ok_or_else(||format!("numeric {key} required"))}
fn ns(v:&Value,key:&str)->Result<Duration,String>{Ok(Duration::from_nanos(number(v,key)?))}
pub fn verify(v:&Value)->Result<Value,String>{
    let start=ns(v,"start_ns")?;let finish=ns(v,"finish_ns")?;let elapsed=ns(v,"elapsed_ns")?;
    let dates: [[u64;2];2]=serde_json::from_value(v.get("dates").ok_or("cert dates required")?.clone()).map_err(|e|e.to_string())?;
    let policy=v.get("policy").and_then(Value::as_str).ok_or("authenticated policy required")?;
    let phase=v.get("phase").and_then(Value::as_str).ok_or("explicit clock evidence phase required")?;
    if phase=="initial-admission" {
        if !matches!(policy,"legacy-browser-450"|"fresh-kvm-pairing-v1"){return Err("unknown clock policy".into());}
        crate::network::validate_browser_clock_window(start,finish,elapsed,&dates)?;
        if policy=="fresh-kvm-pairing-v1" {
            let args:Vec<String>=serde_json::from_value(v.get("argv").ok_or("argv required")?.clone()).map_err(|e|e.to_string())?;
            x86_wall_clock::validate_topology(&args,v.get("bundle").and_then(Value::as_str).ok_or("bundle proof required")?)?;
        }
        return Ok(json!({"phase":phase,"policy":policy,"initial_admitted":true,"qualified":false}));
    }
    if phase!="final"{return Err("unrecognized clock phase".into());}
    match policy{
        "legacy-browser-450"=>crate::network::validate_browser_clock_window(start,finish,elapsed,&dates)?,
        "fresh-kvm-pairing-v1"=>{
            let args:Vec<String>=serde_json::from_value(v.get("argv").ok_or("argv required")?.clone()).map_err(|e|e.to_string())?;
            let bundle=v.get("bundle").and_then(Value::as_str).ok_or("bundle proof required")?;
            let raw=v.get("observations").and_then(Value::as_array).ok_or("actual serial observations required")?;
            let reads=v.get("reads").and_then(Value::as_array).ok_or("actual serial read intervals required")?;
            if reads.is_empty(){return Err("empty serial history".into());}
            let mut cursor=0;let mut previous:Option<&Value>=None;let mut producer:Option<&Value>=None;
            for (index,read) in reads.iter().enumerate(){
                let begin=number(read,"begin")?;let end=number(read,"end")?;let before=number(read,"before_ns")?;let after=number(read,"after_ns")?;
                let mb=number(read,"mono_before_ns")?;let ma=number(read,"mono_after_ns")?;
                if begin!=cursor || end<begin || end-begin>65536 || number(read,"size")?<begin || after<before || ma<mb || ma-mb>2_000_000_000{return Err("invalid serial read interval/offset".into());}
                let identity=read.get("identity").and_then(Value::as_array).ok_or("serial file identity required")?;
                if identity.len()!=2 || identity.iter().any(|v|v.as_u64().is_none()){return Err("serial inode/device proof required".into());}
                if index==0 && (begin!=0 || end!=0 || number(read,"size")?!=0){return Err("observer must precede log production".into());}
                if let Some(last)=previous{
                    let lm=number(last,"mono_before_ns")?;let lw=number(last,"before_ns")?;
                    if ma<lm || ma-lm>2_000_000_000 || before<lw || (after-lw).abs_diff(ma-lm)>2_000_000_000 || read.get("identity")!=last.get("identity"){return Err("poll gap/producer file/host discontinuity".into());}
                }
                let current=read.get("producer").ok_or("producer field required")?;
                if !current.is_null(){if let Some(old)=producer {if old!=current{return Err("serial producer changed".into());}}producer=Some(current);}
                else if end>begin || producer.is_some(){return Err("unbound or lost serial producer".into());}
                cursor=end;previous=Some(read);
            }
            let last_after=number(reads.last().unwrap(),"after_ns")?;
            if number(v,"finish_ns")?.checked_sub(last_after).ok_or("serial read after finish")?>2_000_000_000 {
                return Err("serial observation stopped before final qualification".into());
            }
            let mut observations=Vec::new();let mut last_end=0;
            for entry in raw{
                let begin=number(entry,"begin")?;let end=number(entry,"end")?;
                if end<=begin || begin<last_end{return Err("ordered unique serial offsets required".into());}last_end=end;
                let lower=usize::try_from(number(entry,"lower_poll")?).map_err(|_|"poll index overflow")?;
                let upper=usize::try_from(number(entry,"upper_poll")?).map_err(|_|"poll index overflow")?;
                if lower>upper{return Err("reversed poll bracket".into());}
                let low=reads.get(lower).ok_or("missing lower poll")?;let high=reads.get(upper).ok_or("missing upper poll")?;
                if number(entry,"before_ns")?!=number(low,"before_ns")? || number(entry,"after_ns")?!=number(high,"after_ns")? || number(entry,"mono_before_ns")?!=number(low,"mono_before_ns")? || number(entry,"mono_after_ns")?!=number(high,"mono_after_ns")? || begin<number(low,"begin")? || end>number(high,"end")? || end>cursor || number(entry,"mono_after_ns")?.checked_sub(number(entry,"mono_before_ns")?).ok_or("reversed mono bracket")?>2_000_000_000{return Err("clock record not covered by actual serial reads".into());}
                let line=entry.get("line").and_then(Value::as_str).ok_or("raw clock line required")?;
                let sample=x86_wall_clock::parse_record(line)?.ok_or("actual native clock record required")?;
                observations.push(Observation{sample,before:ns(entry,"before_ns")?,after:ns(entry,"after_ns")?});
            }
            x86_wall_clock::validate_window(start,finish,elapsed,&dates,&observations,&args,bundle)?;
        },
        _=>return Err("unrecognized authenticated clock policy".into()),
    }
    Ok(json!({"policy":policy,"qualified":true}))
}
