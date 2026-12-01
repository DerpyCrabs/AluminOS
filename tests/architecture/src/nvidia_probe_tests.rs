#[path = "../../../kernel/src/nvidia/nvidia_probe.rs"]
mod probe;
use aluminos_pci::*;

#[test]
fn dma_probe_words_distinguish_every_offset_in_a_full_transfer() {
    let values: std::collections::BTreeSet<_> = (0..16384).map(probe::pattern).collect();
    assert_eq!(values.len(),16384);
    assert!(!values.contains(&0));
}
struct Config([[u8; 256]; 3]);
impl ConfigRead for Config {
    type Error = ();
    fn read(&mut self, a: Address, o: usize, w: Width) -> Result<u32, ()> {
        let index = match (a.bus, a.device(), a.function()) {
            (0, 2, 0) => 0, (1, 0, 0) => 1, (1, 0, 1) => 2, _ => return Ok(u32::MAX),
        };
        let bytes = &self.0[index];
        Ok((0..w.bytes()).fold(0, |value, i| value | u32::from(bytes[o+i]) << (8*i)))
    }
}
fn inventory() -> Vec<Function> {
    let mut c = Config([[0; 256]; 3]);
    c.0[0][..4].copy_from_slice(&[0x36, 0x1b, 0x0c, 0]);
    c.0[0][0x0a] = 4; c.0[0][0x0b] = 6; c.0[0][0x0e] = 1;
    c.0[0][0x19] = 1; c.0[0][0x1a] = 1;
    c.0[1][..4].copy_from_slice(&[0xde, 0x10, 0x31, 0x25]);
    c.0[1][0x0b] = 3; c.0[1][0x0e] = 0x80;
    c.0[2][..4].copy_from_slice(&[0xde, 0x10, 0x8e, 0x22]);
    c.0[2][0x0a] = 3; c.0[2][0x0b] = 4;
    let windows = [BusWindow::new(0, 1).unwrap()];
    let roots = [Root::new(0, 0, &windows).unwrap()];
    let mut functions = Vec::new();
    enumerate(&mut c, &roots, Limits::default(), |f| functions.push(*f)).unwrap();
    functions
}
#[test]
fn a2000_requires_complete_pair_behind_dedicated_root_port() {
    let good = inventory();
    let accepted = probe::discover(&good).unwrap();
    assert_eq!(accepted.gpu.device_id, 0x2531);
    assert_eq!(accepted.audio.device_id, 0x228e);
    for missing in 0..3 {
        let mut functions = good.clone(); functions.remove(missing);
        assert!(probe::discover(&functions).is_err());
    }
    for mutation in 0..6 {
        let mut functions = good.clone();
        match mutation {
            0 => functions.push(good[1]),
            1 => functions[1].address = Address::new(0, 0, 0, 0).unwrap(),
            2 => functions[2].address = Address::new(0, 2, 0, 1).unwrap(),
            3 => functions[1].class = 4,
            4 => functions[0].bridge.as_mut().unwrap().subordinate = 2,
            5 => functions[0].address = Address::new(0, 3, 2, 0).unwrap(),
            _ => unreachable!(),
        }
        assert!(probe::discover(&functions).is_err(), "mutation {mutation}");
    }
}
