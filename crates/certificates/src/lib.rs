//! The program that orders the certificates of a site from an authority such as Let's Encrypt, and
//! renews them. It has no port. It proves over the front for pages that a name is ours, and it
//! gives the front the certificate as a file.
//!
//! Now it orders the one for pages. The one for desk phones is still brought by a person.

// Whatever the program says goes through its log, which nobody waits for.
#![deny(clippy::print_stdout, clippy::print_stderr)]
// Tests have addresses of this machine, and no names.
#![cfg_attr(test, allow(clippy::disallowed_methods))]

mod asking;
mod files;
mod limits;
mod order;
mod renewal;
mod settings;
#[cfg(test)]
#[path = "../tests/support/stand_in.rs"]
mod stand_in;

use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    process::ExitCode,
    time::Duration,
};

use front::{Begun, PROOF, StartError};
use tokio::{
    runtime, select,
    signal::unix::{SignalKind, signal},
    time::sleep,
};
use types::Timestamp;

use crate::{
    order::{Authority, Patience},
    renewal::Renewal,
    settings::Settings,
};

/// The whole program: reads the environment, and runs until it is asked to end.
pub fn main() -> ExitCode {
    let Some(begun) = front::begin(io::stderr()) else {
        // Without the thread that writes, nothing can be said.
        return ExitCode::FAILURE;
    };
    let ended = Settings::from_env().and_then(|settings| run(settings, &begun));
    match ended {
        Ok(()) => {
            begun.say("ends");
            ExitCode::SUCCESS
        }
        Err(error) => {
            begun.say(format_args!("cannot start: {error}"));
            ExitCode::FAILURE
        }
    }
}

/// How long the program sleeps before it looks again.
fn sane(next: Duration) -> Duration {
    next.clamp(limits::PAUSE, limits::LOOK)
}

fn run(settings: Settings, begun: &Begun) -> Result<(), StartError> {
    if settings.for_tests {
        begun.say("runs with a setting that is only for tests, which no installed program has");
    }
    if settings.has_phones {
        begun.say("orders no certificate for desk phones yet, so a person has to bring it");
    }
    let renewal = Renewal {
        name: settings.name,
        front: settings.folder.join("tls/web"),
        account: settings.folder.join("certificates"),
        state: settings.folder.join("certificates-state"),
        authority: Authority {
            directory: settings.directory,
            roots: settings.roots,
            patience: Patience::default(),
        },
        clock: &Timestamp::now,
        say: &|line| begun.say(line),
    };
    let runtime = runtime::Builder::new_current_thread().enable_all().build();
    let listens = runtime.and_then(|runtime| {
        let asked = {
            let _inside = runtime.enter();
            signal(SignalKind::terminate())
                .and_then(|one| Ok((one, signal(SignalKind::interrupt())?)))
        };
        asked.map(|asked| (runtime, asked))
    });
    // Where it can listen, it does before anything on the disk changes: asked to end from here
    // on, it ends well.

    // What a program has left that was killed. Most of it has a key in it, so it goes even when
    // this one cannot start.
    let folders = [&renewal.front, &renewal.account, &renewal.state];
    let left = folders.map(|folder| files::remove_new(folder));
    let left = left.into_iter().collect::<io::Result<()>>();
    left.and_then(|()| files::remove(&renewal.front.join(PROOF)))
        .map_err(StartError::System)?;
    let (runtime, (mut asked, mut interrupted)) = listens.map_err(StartError::System)?;
    begun.say(format_args!(
        "looks after the certificate for {}",
        renewal.name
    ));

    let mut pause = Duration::ZERO;
    loop {
        let round = async {
            select! {
                // Asked to end before a look begins, it begins none.
                biased;
                _ = asked.recv() => None,
                _ = interrupted.recv() => None,
                next = async { sleep(pause).await; renewal.look().await } => Some(next),
            }
        };
        // A fault of ours or of a library ends this look and not the program, which would come
        // back at once and do the same again. The order is counted by then.
        match catch_unwind(AssertUnwindSafe(|| runtime.block_on(round))) {
            Ok(None) => break,
            Ok(Some(next)) => pause = sane(next),
            Err(_) => pause = limits::LOOK,
        }
    }
    // Somebody may still wait for the answer to a name, and nobody waits for them.
    runtime.shutdown_background();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_never_sleeps_for_long_and_never_not_at_all() {
        let minute = Duration::from_secs(60);
        for (next, pause) in [
            (Duration::ZERO, Duration::from_secs(1)),
            (minute, minute),
            (Duration::MAX, 10 * minute),
        ] {
            assert_eq!(sane(next), pause);
        }
    }
}
