use alloc::boxed::Box;

use rustls::crypto::hash;
use sha2::Digest;

pub(crate) enum Algorithm { Sha256, Sha384 }

impl hash::Hash for Algorithm {
    fn start(&self) -> Box<dyn hash::Context> {
        match self {
            Self::Sha256 => Box::new(Context(sha2::Sha256::new())),
            Self::Sha384 => Box::new(Context(sha2::Sha384::new())),
        }
    }
    fn hash(&self, data: &[u8]) -> hash::Output {
        match self {
            Self::Sha256 => hash::Output::new(&sha2::Sha256::digest(data)),
            Self::Sha384 => hash::Output::new(&sha2::Sha384::digest(data)),
        }
    }
    fn algorithm(&self) -> hash::HashAlgorithm {
        match self { Self::Sha256 => hash::HashAlgorithm::SHA256, Self::Sha384 => hash::HashAlgorithm::SHA384 }
    }
    fn output_len(&self) -> usize {
        match self { Self::Sha256 => 32, Self::Sha384 => 48 }
    }
}

struct Context<D>(D);
impl<D: Digest + Clone + Send + Sync + 'static> hash::Context for Context<D> {
    fn fork_finish(&self) -> hash::Output {
        hash::Output::new(&self.0.clone().finalize()[..])
    }

    fn fork(&self) -> Box<dyn hash::Context> {
        Box::new(Self(self.0.clone()))
    }

    fn finish(self: Box<Self>) -> hash::Output {
        hash::Output::new(&self.0.finalize()[..])
    }

    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }
}
