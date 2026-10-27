#[path = "../../../kernel/src/boot_https.rs"]
mod boot_https;
#[cfg(test)]
mod tests {
    use super::boot_https::{Config,Error};
    const NONCE:&[u8]=b"0123456789abcdef0123456789abcdef";
    #[test]
    fn copies_boot_storage_and_advances_wall_time() {
        let mut root=vec![0x30,0x03,0x01,0x02,0x03];
        let config=Config::parse(&1_793_044_000u64.to_le_bytes(),&root,NONCE).unwrap();
        root.fill(0);
        assert_eq!(config.root_der(),[0x30,0x03,0x01,0x02,0x03]);
        assert_eq!(config.nonce(),"0123456789abcdef0123456789abcdef");
        assert_eq!(config.unix_seconds(2_999_999_999),Ok(1_793_044_002));
    }
    #[test]
    fn rejects_truncated_time_roots_and_nonce() {
        let time=1_793_044_000u64.to_le_bytes();
        assert!(matches!(Config::parse(&time[..7],b"x",NONCE),Err(Error::Time)));
        assert!(matches!(Config::parse(&0u64.to_le_bytes(),b"x",NONCE),Err(Error::Time)));
        for root in [vec![],vec![0;16385]] {assert!(matches!(Config::parse(&time,&root,NONCE),Err(Error::Root)));}
        for nonce in [b"0123456789abcdef0123456789abcdeF".as_slice(),&NONCE[..31],b"0123456789abcdef0123456789abcdef\n"] {
            assert!(matches!(Config::parse(&time,b"x",nonce),Err(Error::Nonce)));
        }
    }
    #[test]
    fn time_does_not_wrap_or_silently_clamp() {
        let config=Config::parse(&253_402_300_799u64.to_le_bytes(),b"x",NONCE).unwrap();
        assert_eq!(config.unix_seconds(1_000_000_000),Err(Error::Time));
    }
}
