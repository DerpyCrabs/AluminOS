//! No callbacks execute while this state is borrowed. The activation layer must
//! obtain a run permit, release its short borrow, then invoke image callbacks.
use crate::native::{Error, Result};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Cold,
    Starting,
    Live,
    Finishing,
    Finished,
    Failed,
}
pub struct Lifecycle {
    state: State,
}
impl Default for Lifecycle {
    fn default() -> Self {
        Self { state: State::Cold }
    }
}
impl Lifecycle {
    pub fn state(&self) -> State {
        self.state
    }
    pub fn begin_start(&mut self) -> Result<()> {
        if self.state != State::Cold {
            return Err(Error::Busy);
        }
        self.state = State::Starting;
        Ok(())
    }
    pub fn complete_start(&mut self, succeeded: bool) -> Result<()> {
        if self.state != State::Starting {
            return Err(Error::Invalid);
        }
        self.state = if succeeded {
            State::Live
        } else {
            State::Failed
        };
        Ok(())
    }
    pub fn begin_fini(&mut self) -> Result<bool> {
        match self.state {
            State::Live => {
                self.state = State::Finishing;
                Ok(true)
            }
            State::Finishing | State::Finished => Ok(false),
            _ => Err(Error::Busy),
        }
    }
    pub fn complete_fini(&mut self) -> Result<()> {
        if self.state != State::Finishing {
            return Err(Error::Invalid);
        }
        self.state = State::Finished;
        Ok(())
    }
}
