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
    let names=["pub fn attach_shell<","pub fn is_shell_view(","pub(crate) fn install_local(","pub(crate) fn local_available(","pub(crate) fn local_activate(","pub(crate) fn local_stop(","pub(crate) fn local_launch_revision(","pub(crate) fn local_launch_current(","pub(crate) fn local_retired("];
    let methods=names.iter().map(|name|method(&source,name)).collect::<Vec<_>>().join("\n");let output=format!("impl AttachmentState<'_> {{\n{methods}\n}}\n");
    let out=std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());std::fs::write(out.join("production_shell_attachment.rs"),output).unwrap();
    // Host composition tests include the actual kernel adapter. Production
    // kernel builds get their own authenticated table from kernel/build.rs.
    let assets=out.join("test-empty-assets.rs");std::fs::write(&assets,"pub const MANIFEST_SHA256:&str=\"\";pub const ASSETS:&[(&str,&str,&[u8])]=&[];\n").unwrap();println!("cargo:rustc-env=ALUMINOS_DERP_ASSETS_TABLE={}",assets.display());
    let library=out.join("test-empty-library.rs");std::fs::write(&library,"pub const MANIFEST_SHA256:&str=\"\";pub const FILES:&[(&str,&[u8])]=&[];\n").unwrap();println!("cargo:rustc-env=ALUMINOS_DERP_LIBRARY_TABLE={}",library.display());

}
