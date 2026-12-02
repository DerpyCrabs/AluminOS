// SPDX-License-Identifier: MIT
//! A chooser belongs to the requesting document until navigation or dismissal.
use alloc::{string::String, vec::Vec};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Document {
    pub view: u64,
    pub page: u64,
    pub document: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DialogError {
    Busy,
    Closed,
    InvalidSelection,
    Exhausted,
}

/// The platform owns native dialogs and the file handles returned by selection.
pub trait DialogHost {
    type Error;

    fn select_files(
        &mut self,
        ticket: u64,
        multiple: bool,
        accept: &[String],
    ) -> Result<(), Self::Error>;
    fn dismiss(&mut self, ticket: u64);
    fn open_download(&mut self, path: &str) -> Result<(), Self::Error>;
    fn reveal_download(&mut self, path: &str) -> Result<(), Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum ShowError<E> {
    Chooser(DialogError),
    Host(E),
}

#[derive(Default)]
pub struct FileChooser {
    sequence: u64,
    pending: Option<(u64, Document, bool)>,
}

impl FileChooser {
    pub fn show<H: DialogHost>(
        &mut self,
        host: &mut H,
        owner: Document,
        multiple: bool,
        accept: &[String],
    ) -> Result<u64, ShowError<H::Error>> {
        let ticket = self.begin(owner, multiple).map_err(ShowError::Chooser)?;
        if let Err(error) = host.select_files(ticket, multiple, accept) {
            self.dismiss(owner);
            return Err(ShowError::Host(error));
        }
        Ok(ticket)
    }

    pub fn cancel(&mut self, host: &mut impl DialogHost, owner: Document) {
        if let Some(ticket) = self.dismiss(owner) {
            host.dismiss(ticket);
        }
    }

    pub fn begin(&mut self, owner: Document, multiple: bool) -> Result<u64, DialogError> {
        if self.pending.is_some() {
            return Err(DialogError::Busy);
        }
        let ticket = self.sequence.checked_add(1).ok_or(DialogError::Exhausted)?;
        self.sequence = ticket;
        self.pending = Some((ticket, owner, multiple));
        Ok(ticket)
    }

    pub fn dismiss(&mut self, owner: Document) -> Option<u64> {
        let (ticket, current, _) = self.pending?;
        if owner != current {
            return None;
        }
        self.pending = None;
        Some(ticket)
    }

    pub fn finish<F>(
        &mut self,
        owner: Document,
        ticket: u64,
        files: Vec<F>,
    ) -> Result<Vec<F>, DialogError> {
        let (current_ticket, current_owner, multiple) = self.pending.ok_or(DialogError::Closed)?;
        if ticket != current_ticket || owner != current_owner {
            return Err(DialogError::Closed);
        }
        if !multiple && files.len() > 1 {
            return Err(DialogError::InvalidSelection);
        }
        self.pending = None;
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn late_selection_cannot_complete_a_replacement_documents_picker() {
        let first = Document {
            view: 1,
            page: 2,
            document: 3,
        };
        let next = Document {
            document: 4,
            ..first
        };
        let mut picker = FileChooser::default();
        let stale = picker.begin(first, true).unwrap();
        assert_eq!(picker.dismiss(first), Some(stale));
        let current = picker.begin(next, false).unwrap();
        assert_eq!(
            picker.finish(first, stale, vec![1]),
            Err(DialogError::Closed)
        );
        assert_eq!(
            picker.finish(next, current, vec![1, 2]),
            Err(DialogError::InvalidSelection)
        );
        assert_eq!(picker.finish(next, current, vec![2]), Ok(vec![2]));
        assert_eq!(
            picker.finish(next, current, vec![2]),
            Err(DialogError::Closed)
        );
    }
}
