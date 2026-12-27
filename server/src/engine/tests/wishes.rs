//! What somebody wants done with messages, on its way to the engine and back.

use ::types::{ExtensionId, MessageId, RecordId, RequestId};
use link::Entry;

use super::*;
use crate::{
    db::Task,
    fake_engine::CANNOT_CHANGE,
    voicemail::{
        CarryOut, NotDone,
        office::{extension_id, message_id},
    },
};

fn one() -> (ExtensionId, MessageId) {
    (extension_id(1), message_id(1))
}

impl Setup {
    /// The engine has said how it is.
    async fn that_takes_messages(timing: EngineTiming) -> Self {
        let setup = Self::with(timing, false).await;
        setup.fake.start_again();
        setup.until_it_takes(Some(true)).await;
        setup
    }

    /// One that takes them also has the newest site, without which no mailbox is erased.
    async fn until_it_takes(&self, takes_them: Option<bool>) {
        let is_so = || {
            let has_site = takes_them != Some(true) || self.engine.has_site();
            self.engine.takes_messages() == takes_them && has_site
        };
        until(|| async { is_so().then_some(()) }).await;
    }

    async fn until_asked(&self, times: usize) {
        until(|| async { (self.fake.changes().len() == times).then_some(()) }).await;
    }
}

#[tokio::test]
async fn the_engine_does_what_somebody_wants() {
    let setup = Setup::that_takes_messages(QUICK).await;
    let (extension, message) = one();
    for task in [
        Task::MarkHeard(extension, message),
        Task::Delete(extension, message),
        Task::Erase(extension),
    ] {
        assert_eq!(setup.engine.carry_out(task).await, Ok(()));
    }
    let request = RequestId;
    let expected = [
        Order::MarkHeard {
            request: request(1),
            extension,
            message,
        },
        Order::DeleteMessage {
            request: request(2),
            extension,
            message,
        },
        Order::EraseMessages {
            request: request(3),
            extension,
        },
    ];
    assert_eq!(setup.fake.changes(), expected);
}

#[tokio::test]
async fn what_is_not_done_is_said() {
    let setup = Setup::that_takes_messages(QUICK).await;
    let task = Task::Erase(one().0);
    setup.fake.keeps_messages(true);
    let failed = Err(NotDone::Failed(CANNOT_CHANGE.into()));
    assert_eq!(setup.engine.carry_out(task).await, failed);

    // An engine from before it took any would not even know the order.
    setup.fake.takes_messages(false);
    setup.until_it_takes(Some(false)).await;
    let impossible = Err(NotDone::Impossible);
    assert_eq!(setup.engine.carry_out(task).await, impossible);

    setup.fake.stop();
    setup.until_it_takes(None).await;
    let unreachable = Err(NotDone::Unreachable);
    assert_eq!(setup.engine.carry_out(task).await, unreachable);
    assert_eq!(setup.fake.changes().len(), 1);
}

/// With other data than ours, a mailbox that we do not know may be somebody's.
#[tokio::test]
async fn no_mailbox_is_erased_while_the_engine_goes_by_other_data() {
    let setup = Setup::that_takes_messages(QUICK).await;
    let (extension, message) = one();
    let theirs = link::Site {
        database: DatabaseId::parse(&"7".repeat(32)).unwrap(),
        ..setup.fake.site().unwrap()
    };
    setup.fake.stop();
    setup.until_it_takes(None).await;
    setup.fake.has(Some(theirs));
    setup.fake.start_again();
    setup.until_trouble(Some("other_database")).await;
    until(|| async {
        let _ = setup.engine.look();
        (setup.engine.takes_messages() == Some(true)).then_some(())
    })
    .await;
    let erase = setup.engine.carry_out(Task::Erase(extension)).await;
    assert_eq!(erase, Err(NotDone::Waits));
    // What somebody wants for one message of theirs is another matter.
    let delete = Task::Delete(extension, message);
    assert_eq!(setup.engine.carry_out(delete).await, Ok(()));
    assert_eq!(setup.fake.changes().len(), 1);
}

/// Whoever waits hears it at once. The next connection does not go on with it by itself.
#[tokio::test]
async fn an_engine_that_goes_away_has_not_done_it() {
    let timing = EngineTiming {
        done_within: Duration::from_secs(60 * 60),
        ..QUICK
    };
    let setup = Setup::that_takes_messages(timing).await;
    setup.fake.goes_wrong(Fault::NoAnswer);
    let task = Task::Erase(one().0);
    let stop = async {
        setup.until_asked(1).await;
        setup.fake.stop();
    };
    let (done, ()) = tokio::join!(setup.engine.carry_out(task), stop);
    assert_eq!(done, Err(NotDone::Unreachable));

    setup.fake.goes_wrong(Fault::None);
    setup.fake.start_again();
    setup.until_it_takes(Some(true)).await;
    assert_eq!(setup.engine.carry_out(task).await, Ok(()));
    assert_eq!(setup.fake.changes().len(), 2);
}

#[tokio::test]
async fn an_engine_that_says_nothing_about_it_is_not_waited_for_for_ever() {
    let timing = EngineTiming {
        done_within: Duration::from_millis(100),
        ..QUICK
    };
    let setup = Setup::that_takes_messages(timing).await;
    setup.fake.goes_wrong(Fault::NoAnswer);
    let task = Task::Erase(one().0);
    let unreachable = Err(NotDone::Unreachable);
    assert_eq!(setup.engine.carry_out(task).await, unreachable);
    setup.fake.goes_wrong(Fault::None);
    assert_eq!(setup.engine.carry_out(task).await, Ok(()));
}

#[tokio::test]
async fn the_engine_gets_one_after_the_other() {
    let setup = Setup::that_takes_messages(QUICK).await;
    setup.fake.goes_wrong(Fault::NoAnswer);
    let (extension, message) = one();
    let ask = |task| {
        let engine = setup.engine.clone();
        tokio::spawn(async move { engine.carry_out(task).await })
    };
    let first = ask(Task::Delete(extension, message));
    setup.until_asked(1).await;
    let second = ask(Task::Erase(extension));
    setup.wait_in_vain().await;
    assert_eq!(setup.fake.changes().len(), 1);

    // Nobody waits for the first one any more.
    first.abort();
    setup.until_asked(2).await;
    second.abort();
}

/// The journal says that there is a message, so nobody waits for the next look at the folder.
#[tokio::test]
async fn a_new_message_is_looked_for_at_once() {
    let setup = Setup::new().await;
    let call = Entry::MessageLeft {
        record: RecordId::parse(&"a".repeat(32)).unwrap(),
        extension: setup.fake.id_of("101"),
        message: message_id(1),
        seconds: 12,
    };
    setup.fake.writes(link::Store::Calls, call);
    until(|| async { (setup.fake.unconfirmed() == 0).then_some(()) }).await;
    let told = timeout(Duration::from_secs(20), setup.messages.is_told()).await;
    assert_eq!(told, Ok(()));

    // Nothing else says that.
    let other = Entry::Started;
    setup.fake.writes(link::Store::Calls, other);
    until(|| async { (setup.fake.unconfirmed() == 0).then_some(()) }).await;
    let told = timeout(Duration::from_millis(50), setup.messages.is_told()).await;
    assert!(told.is_err());
}
