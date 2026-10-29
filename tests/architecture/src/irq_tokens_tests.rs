#[path = "../../../kernel/src/irq_tokens.rs"]
mod tokens;
use tokens::{Error, Stack};
#[test]
fn cpu_domains_lifo_and_generation_reject_without_consuming_owner() {
    let mut a = Stack::<u64, 2>::new(0);
    let mut b = Stack::<u64, 2>::new(1);
    let outer = a.push(0x340).unwrap();
    let other = b.push(0x3c0).unwrap();
    assert_ne!(outer, other);
    assert_eq!(b.pop(outer), Err(Error::WrongCpu));
    assert_eq!(a.pop(other), Err(Error::WrongCpu));
    let inner = a.push(0x3c0).unwrap();
    assert_eq!(a.push(0), Err(Error::Capacity));
    assert_eq!(a.pop(outer), Err(Error::Order));
    assert_eq!(a.depth(), 2);
    assert_eq!(a.pop(inner), Ok(0x3c0));
    assert_eq!(a.pop(outer), Ok(0x340));
    assert_eq!(b.pop(other), Ok(0x3c0));
    let fresh = a.push(0x340).unwrap();
    assert_ne!(fresh, outer);
    assert_eq!(a.pop(outer), Err(Error::Order));
    assert_eq!(a.pop(fresh), Ok(0x340));
}
