#![cfg(test)]
extern crate alloc;
#[path = "../../../kernel/src/network_guest.rs"]
mod guest;
use guest::{Ciphertext, Error, Response, SendFailure};

const NONCE: &str = "0123456789abcdef0123456789abcdef";
fn body() -> String { format!("AluminOS HTTPS nonce={NONCE}\n") }
fn response() -> Vec<u8> {
    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\n\r\n{}", body().len(), body()).into_bytes()
}
fn reject(bytes: &[u8]) {
    let mut p = Response::new(NONCE).unwrap();
    assert!(p.feed(bytes).is_err(), "unexpected acceptance: {:?}", String::from_utf8_lossy(bytes));
    assert!(!p.complete());
    assert!(p.feed(&response()).is_err(), "parse errors must be sticky");
}
#[test]
fn request_identity_is_exact() {
    assert_eq!(guest::REQUEST, b"GET /aluminos HTTP/1.1\r\nHost: aluminos.test\r\nConnection: close\r\n\r\n");
}
#[test]
fn every_split_and_bytewise_reassembly() {
    let wire = response();
    for split in 0..=wire.len() {
        let mut p = Response::new(NONCE).unwrap();
        p.feed(&wire[..split]).unwrap();
        assert_eq!(p.complete(), split == wire.len());
        p.feed(&wire[split..]).unwrap();
        assert!(p.complete());
    }
    let mut p = Response::new(NONCE).unwrap();
    for (i, byte) in wire.iter().enumerate() {
        p.feed(&[*byte]).unwrap();
        assert_eq!(p.complete(), i + 1 == wire.len());
    }
}
#[test]
fn all_truncated_prefixes_remain_incomplete() {
    let wire = response();
    for end in 0..wire.len() {
        let mut p = Response::new(NONCE).unwrap();
        p.feed(&wire[..end]).unwrap();
        assert!(!p.complete());
    }
}
#[test]
fn status_length_and_framing_are_authenticated_requirements() {
    let valid = String::from_utf8(response()).unwrap();
    for (from, to) in [
        ("200 OK", "404 OK"), ("200 OK", "2000 OK"), ("HTTP/1.1", "HTTP/1.0"),
        ("Content-Length:", "Missing-Length:"), ("Content-Length:", " Content-Length:"),
        ("Content-Length:", "Content-Length :"), ("Content-Length: 54", "Content-Length: 55"),
        ("Content-Length: 54", "Content-Length: 53"), ("Content-Length: 54", "Content-Length: +54"),
        ("Content-Length: 54", "Content-Length: 999999999999999999999999999999"),
        ("Content-Type: text/plain", "Content-Length: 54"),
        ("Content-Type: text/plain", "Transfer-Encoding: chunked"),
        ("Content-Type: text/plain", "Transfer-Encoding: identity"),
        ("Content-Type: text/plain", "X-Test: bad\nvalue"),
        ("Content-Type: text/plain", "X-Test: bad\0value"),
    ] { assert!(valid.contains(from), "mutation must change input"); reject(valid.replace(from, to).as_bytes()); }
    let mut extra = response(); extra.push(b'x'); reject(&extra);
}
#[test]
fn expected_nonce_and_entire_body_must_match() {
    let wire = response();
    for i in wire.len() - body().len()..wire.len() {
        let mut wrong = wire.clone(); wrong[i] ^= 1; reject(&wrong);
    }
    assert!(Response::new("0123456789ABCDEF0123456789abcdef").is_err());
    assert!(Response::new("short").is_err());
}
#[test]
fn header_case_and_ows_are_allowed_but_size_is_bounded() {
    let valid = String::from_utf8(response()).unwrap().replace("Content-Length: 54", "cOnTeNt-LeNgTh:\t54 \t");
    let mut p = Response::new(NONCE).unwrap();
    p.feed(valid.as_bytes()).unwrap(); assert!(p.complete());
    reject(&vec![b'x'; 8193]);
}
#[test]
fn backpressure_retains_identical_allocation_and_order() {
    let input: Vec<u8> = (0..18000).map(|i| (i % 251) as u8).collect();
    let mut pending = Ciphertext::new();
    pending.append(input[..9000].to_vec()).unwrap();
    pending.append(input[9000..].to_vec()).unwrap();
    let mut output = Vec::new();
    let mut first = None;
    for _ in 0..20 {
        pending.send_one::<()>(|bytes| {
            assert_eq!(&bytes[..], &input[..4096]);
            let ptr = bytes.as_ptr() as usize;
            assert_eq!(*first.get_or_insert(ptr), ptr);
            Err(SendFailure::Blocked(bytes))
        }).unwrap();
    }
    while !pending.is_empty() {
        pending.send_one::<()>(|bytes| {
            assert!(!bytes.is_empty() && bytes.len() <= 4096);
            output.extend(bytes); Ok(())
        }).unwrap();
    }
    assert_eq!(output, input);
    pending.send_one::<()>(|_| panic!("empty queue must not send")).unwrap();
}
#[test]
fn queue_bound_is_atomic_and_capacity_recovers_after_acceptance() {
    let mut pending = Ciphertext::new();
    pending.append(vec![42; 262144]).unwrap();
    assert_eq!(pending.append(vec![99]), Err(Error::Capacity));
    pending.send_one::<()>(|bytes| { assert_eq!(bytes, vec![42; 4096]); Ok(()) }).unwrap();
    pending.append(vec![99; 4096]).unwrap();
    let mut output = Vec::new();
    while !pending.is_empty() {
        pending.send_one::<()>(|bytes| { output.extend(bytes); Ok(()) }).unwrap();
    }
    assert_eq!(output, [vec![42; 262144 - 4096], vec![99; 4096]].concat());
}
#[test]
fn fatal_send_is_not_mistaken_for_backpressure() {
    let mut pending = Ciphertext::new(); pending.append(vec![1]).unwrap();
    assert_eq!(pending.send_one(|_| Err(SendFailure::Fatal(7))), Err(7));
}
