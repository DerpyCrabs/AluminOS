//! Numerical admission policy only: bounds must come from authenticated owners.
use crate::StackInfo;
pub const MIN_STACK:usize=1024*1024;
// Reserve 768 KiB below current RSP for mapper + nested inspectors/callers.
// The retained change_owned probe alone uses 197496 bytes. This conservative
// policy is not a hardware measurement or authority minted from these numbers.
pub const MAPPING_ALLOWANCE:usize=768*1024;
pub fn admits_stack(stack:Option<StackInfo>,sp:usize)->bool {
    let Some(stack)=stack else{return false;};
    stack.size>=MIN_STACK && stack.contains(sp,1)
        && sp.checked_sub(stack.base).is_some_and(|remaining|remaining>=MAPPING_ALLOWANCE)
}
/// Native Host map/unmap errors may poison Host. Never propagate such an error
/// into a Host-touching destructor. fatal must not unwind, schedule or touch Host.
pub fn mapping_result<T,E>(result:core::result::Result<T,E>,fatal:fn()->!)->T {
    match result {Ok(value)=>value,Err(_)=>fatal()}
}
