// Extract the actual production attachment/identity methods for the owner
// integration regression; generated test code stays in Cargo OUT_DIR only.
fn method<'a>(source:&'a str,name:&str)->&'a str{
    let start=source.find(name).expect("production attachment method");
    assert_eq!(source.matches(name).count(),1,"unique production method");
    let open=start+source[start..].find('{').unwrap();let mut depth=0;
    for(index,byte)in source.as_bytes().iter().enumerate().skip(open){match byte{b'{'=>depth+=1,b'}'=>{depth-=1;if depth==0{return &source[start..=index];}},_=>{}}}
    panic!("unterminated production method")
}
fn main(){
    let root=std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());let path=root.join("../../kernel/src/browser_services.rs");
    println!("cargo:rerun-if-changed={}",path.display());let source=std::fs::read_to_string(path).unwrap();
    let output=format!("impl AttachmentState<'_> {{\n{}\n{}\n}}\n",method(&source,"pub fn attach_shell<"),method(&source,"pub fn is_shell_view("));
    std::fs::write(std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("production_shell_attachment.rs"),output).unwrap();
}
