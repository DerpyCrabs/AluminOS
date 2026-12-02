// SPDX-License-Identifier: MIT

/// Operations on one candidate credential. The platform retains the plaintext,
/// encryption key, expected catalog revision, and freshly allocated secret ID.
pub trait SecretStore {
    type Error;
    fn prepare(&mut self) -> Result<(), Self::Error>;
    fn encrypt(&mut self) -> Result<(), Self::Error>;
    fn publish(&mut self) -> Result<(), Self::Error>;
    fn abandon(&mut self) -> Result<(), Self::Error>;
}

pub fn save<S: SecretStore>(store: &mut S) -> Result<(), S::Error> {
    store.prepare()?;
    if let Err(error) = store.encrypt().and_then(|_| store.publish()) {
        store.abandon()?;
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;
    struct Store {
        calls: Vec<u8>,
        fail: u8,
    }
    impl Store {
        fn call(&mut self, step: u8) -> Result<(), u8> {
            self.calls.push(step);
            if self.fail == step { Err(step) } else { Ok(()) }
        }
    }
    impl SecretStore for Store {
        type Error = u8;
        fn prepare(&mut self) -> Result<(), u8> {
            self.call(0)
        }
        fn encrypt(&mut self) -> Result<(), u8> {
            self.call(1)
        }
        fn publish(&mut self) -> Result<(), u8> {
            self.call(2)
        }
        fn abandon(&mut self) -> Result<(), u8> {
            self.call(3)
        }
    }
    #[test]
    fn abandon_only_after_reserving_an_unpublished_secret() {
        for (fail, expected) in [
            (0, &[0][..]),
            (1, &[0, 1, 3]),
            (2, &[0, 1, 2, 3]),
            (4, &[0, 1, 2]),
        ] {
            let mut store = Store {
                calls: Vec::new(),
                fail,
            };
            assert_eq!(save(&mut store), if fail < 3 { Err(fail) } else { Ok(()) });
            assert_eq!(store.calls, expected);
        }
    }
}
