//! Telling whoever follows the signed-in account that it changed, so that nobody has to ask.

use std::sync::mpsc::{self, Receiver, Sender};

#[derive(Default)]
pub(crate) struct AccountWatch {
    seen: Option<String>,
    tell: Vec<Sender<()>>,
}

impl AccountWatch {
    pub(crate) fn add(&mut self) -> Receiver<()> {
        let (tell, told) = mpsc::channel();
        self.tell.push(tell);
        told
    }

    pub(crate) fn look(&mut self, account: Option<&str>) {
        if self.seen.as_deref() != account {
            self.seen = account.map(str::to_owned);
            self.tell.retain(|t| t.send(()).is_ok());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn told_of_a_sign_in_and_a_sign_out_and_nothing_else() {
        let mut watch = AccountWatch::default();
        let told = watch.add();
        watch.look(None);
        assert!(told.try_recv().is_err());
        for _ in 0..3 {
            watch.look(Some("me"));
        }
        watch.look(None);
        assert_eq!(told.try_iter().count(), 2);
    }
}
