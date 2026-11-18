// Reuse the exact production common request admission in the composition test.
fn item<'a>(source:&'a str,name:&str)->&'a str{
    let start=source.find(name).expect("production admission item");assert_eq!(source.matches(name).count(),1);
    let open=start+source[start..].find('{').unwrap();let mut depth=0;
    for(index,byte)in source.as_bytes().iter().enumerate().skip(open){match byte{b'{'=>depth+=1,b'}'=>{depth-=1;if depth==0{return &source[start..=index];}},_=>{}}}panic!("unterminated production admission item")
}
fn main(){
    let source=std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../kernel/src/browser_services.rs");println!("cargo:rerun-if-changed={}",source.display());let source=std::fs::read_to_string(source).unwrap();
    let methods=["pub unsafe fn start(","unsafe fn start_inner(","fn poll_local(","fn retire_local(","pub(crate) fn local_decision(","pub(crate) fn local_complete("].iter().map(|name|item(&source,name)).collect::<Vec<_>>().join("\n");
    let output=format!("#[derive(Clone,Copy,PartialEq,Eq)]\n{}\nimpl AdmissionState{{\n{methods}\n}}\n",item(&source,"enum ResourceId{"));
    std::fs::write(std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("production_admission.rs"),output).unwrap();
}
