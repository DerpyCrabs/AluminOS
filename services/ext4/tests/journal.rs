use aluminos_ext4::journal::{EncodedTransaction,JournalBlock};
#[test]
fn transaction_owns_escaped_snapshot_and_separates_commit_from_body() {
    let mut block=JournalBlock{block:123,bytes:[b'X';4096]};
    block.bytes[..4].copy_from_slice(&0xc03b3998u32.to_be_bytes());
    let mut source=[block];
    let tx=EncodedTransaction::prepare(17,7,&[1;16],1000,&source,123,456).unwrap();
    source[0].bytes.fill(b'Y');
    assert_eq!(tx.body_blocks(),2);
    assert!(tx.body(2).is_none());
    assert_eq!(&tx.body(1).unwrap()[..4],&[0;4]);
    assert!(tx.body(1).unwrap()[4..].iter().all(|&b|b==b'X'));
    assert_eq!(u32::from_be_bytes(tx.commit()[4..8].try_into().unwrap()),2);
    assert_eq!(u32::from_be_bytes(tx.body(0).unwrap()[4..8].try_into().unwrap()),1);
}
#[test]
fn transaction_bounds_and_unsupported_features_are_explicit() {
    assert!(EncodedTransaction::prepare(17,1,&[0;16],100,&[],0,0).is_err());
    let blocks=[JournalBlock{block:100,bytes:[0;4096]}];
    assert!(EncodedTransaction::prepare(17,1,&[0;16],100,&blocks,0,0).is_err());
    assert!(EncodedTransaction::prepare(0,1,&[0;16],101,&blocks,0,0).is_err());
    assert!(EncodedTransaction::prepare(17,1,&[0;16],101,&blocks,0,1000000000).is_err());
}
