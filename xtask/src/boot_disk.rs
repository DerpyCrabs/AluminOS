//! One fresh GPT device replaces both the firmware FAT directory and raw root.
use std::{fs,path::{Path,PathBuf},process::Command};
use crate::Arch;
pub fn preflight(root:&Path)->Result<(),String>{
    let status=Command::new("python3").arg(root.join("toolchains/boot/image.py")).arg("--check-tools").status().map_err(|e|e.to_string())?;
    if !status.success(){return Err("GPT tool preflight failed before kernel build".into())}Ok(())
}
pub struct BootDisk {path:PathBuf,manifest:PathBuf,directory:PathBuf}
impl BootDisk {
    pub fn create(root:&Path,directory:&Path,fat:&Path,volume:&Path,arch:Arch)->Result<Self,String>{
        let path=directory.join("boot-disk.raw");let manifest=directory.join("boot-disk.json");
        let output=Command::new("python3").arg(root.join("toolchains/boot/image.py"))
            .arg("--fat").arg(fat).arg("--root").arg(volume).arg("--output").arg(&path)
            .arg("--arch").arg(if arch==Arch::X86_64{"BOOTX64.EFI"}else{"BOOTAA64.EFI"}).output().map_err(|e|e.to_string())?;
        fs::write(directory.join("boot-disk-build.stdout"),&output.stdout).map_err(|e|e.to_string())?;
        fs::write(directory.join("boot-disk-build.stderr"),&output.stderr).map_err(|e|e.to_string())?;
        if !output.status.success(){return Err("GPT disk build failed; see boot-disk-build.stderr".into())}
        let text=String::from_utf8(output.stdout).map_err(|e|e.to_string())?;
        let layout:serde_json::Value=serde_json::from_str(text.lines().last().ok_or("missing GPT layout")?).map_err(|e|e.to_string())?;
        fs::write(&manifest,serde_json::to_vec_pretty(&layout).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
        Ok(Self{path,manifest,directory:directory.to_owned()})
    }
    pub fn arguments(&self,arch:Arch,fat:&Path,volume:&Path,args:&[String])->Result<Vec<String>,String>{
        replace_boot_devices(arch,fat,volume,&self.path,args)
    }
    pub fn extract(&self,root:&Path)->Result<PathBuf,String>{
        let path=self.directory.join("root-after.raw");
        let output=Command::new("python3").arg(root.join("toolchains/boot/extract.py")).arg(&self.path).arg(&self.manifest).arg(&path).output().map_err(|e|e.to_string())?;
        fs::write(self.directory.join("boot-disk-verify.log"),[output.stdout,output.stderr].concat()).map_err(|e|e.to_string())?;
        if !output.status.success(){return Err("GPT/ESP verification or root extraction failed".into())}Ok(path)
    }
}
/// Input launch contract is validated before this transformation. Exactly its
/// two boot storage inputs are changed; firmware executable and ROM pins stay.
pub fn replace_boot_devices(arch:Arch,fat:&Path,volume:&Path,disk:&Path,args:&[String])->Result<Vec<String>,String>{
    for path in [fat,volume,disk] {
        if !path.is_absolute()||path.to_string_lossy().contains([',','\n','\r','\0']){return Err("invalid boot disk path".into())}
    }
    let esp=format!("{}format=raw,readonly=on,file=fat:ro:{}",if arch==Arch::X86_64{"if=none,id=esp,"}else{""},fat.display());
    let old=crate::block::drive(volume,false);let new=crate::block::drive(disk,false);
    let mut result=Vec::new();let(mut esps,mut controllers,mut roots)=(0,0,0);let mut i=0;
    while i<args.len(){
        if args[i]=="-drive"&&args.get(i+1)==Some(&esp){esps+=1;i+=2;continue}
        if args[i]=="-device"&&args.get(i+1).is_some_and(|a|a=="virtio-blk-pci,drive=esp"){controllers+=1;i+=2;continue}
        if args[i]=="-drive"&&args.get(i+1)==Some(&old){roots+=1;result.extend(["-drive".into(),new.clone()]);i+=2;continue}
        result.push(args[i].clone());i+=1;
    }
    if esps!=1||roots!=1||controllers!=usize::from(arch==Arch::X86_64)||result.iter().any(|a|a.contains("file=fat:")){return Err("unexpected boot device contract".into())}
    Ok(result)
}
