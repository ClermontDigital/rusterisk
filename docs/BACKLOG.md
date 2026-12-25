# Backlog

What is left for later. A fault that could stop calls, block an emergency call or let someone in is fixed before the code is merged, and is not kept here.

## Before running in an office

Rusterisk is not ready for production. An office also needs these:

- **Another phone for emergencies,** until a line to the outside has been proven with each model of phone.
- **A test with real phones:** at least three makes of desk phone, a cordless system, an adapter for old phones, and two providers.
- **A week under load** with 200 legs, and a day of fuzzing for each parser.
- **What the pages say about calls to emergency services.** Today no phone line can be set up, and the pages rightly say that these phones cannot make such calls. Before the first line can be set up:
  - Say wherever a page does not know whether a line answers that it does not know, and not "cannot". Otherwise that is a false alarm, and people learn to ignore it. It is so while a page loads and while the server does not answer. It is always so where nobody has signed in, because only an administrator may ask for the status: signing in, setting up, the page after a fault, `/pair`, `/voicemail` and the fixed words in `index.html`. Until the first line exists, "cannot" is true and clearer. After that it needs words that are true with a line and without one:
    - On `/pair` and `/voicemail` and in `index.html`: "Do not count on the office's desk phones in an emergency. Call from a mobile phone."
    - Everywhere else: "This page does not know whether these phones can call emergency services. In an emergency, call from a mobile phone."
    - The band is an alert. A screen reader must not say "cannot" aloud each time that a page loads.
  - Say in the first words of every page when no phone is signed in, although the lines answer. A person at such a phone cannot call for help, and today only a notice says so.
  - Say that a phone line which answers is not yet proven to reach emergency services. Nobody should be told to try it by calling 000.
  - Name offices by their name, not by their number, and say who has to repair it.
  - Check whether the leg of a line is in `legs` and `emergency_legs`. The dialog before the last change is tried again calls each of them a phone.
  - Give the yellow band with these words the warning icon that every notice has, and bolder or larger words. Today it looks like a notice about mail.

## Call engine

- Raise an alert when disk space is low, when journal entries are dropped, and when no line can reach 000.
- Decide which prefixes for an outside line also reach emergency numbers, such as 9-911. The engine, the server and the app must agree.
- Add a setting for the country of the site. In some countries, numbers such as 100 to 104 are emergency numbers, and the app hands those to the mobile's own dialler. The server should refuse them as extensions there.
- Session timers, if a provider needs them.
- `UPDATE` and reliable early replies (`100rel`), if a provider needs them.
- SIP over TLS and encrypted sound for lines, if a provider needs them.
- IPv6 for calls.
- A way for sound of the app through networks that block UDP. Today such a phone cannot talk.
- Hand open sockets to a new engine, so that an update does not end calls between desk phones.
- A buffer for uneven sound from mobile networks, if desk phones cannot cope with it by themselves.
- Lamps that show who is on the phone, and picking up a colleague's call.
- Ringing in turn, parking, queues, conferences and fax.
- More countries in the table of prefixes. Each needs the list of whoever hands out its numbers. The United Kingdom is missing because its regulator does not let programs fetch that list, so a person has to.

## Production setup

- Rebuild the images on a schedule, and watch for security advisories of what is in them.
- Sign the list of image digests of each release, and check it before an update.
- Put a file with the licences of everything in the images into them before the first release. Generate the part for the crates from `Cargo.lock` in the build. Several licences ask for their text to go with the program, and CDLA-Permissive-2.0 asks for its text to go with Mozilla's list of certificates.
- Say in the guide what to do after a break-in at the front for desk phones: its certificate needs a new key, and each of these phones a new name as well as a new password.

## Waking mobile phones

- Run a relay for pushes, so that several sites can share one app without sharing its keys. Until then, each publisher needs its own build of the app.
- Test with real pushes, real phones, mobile networks and the front.
- Let one caller use only a part of the 10 pushes a minute that a phone can get. Someone who redials all the time can use them up, and other calls then do not wake that phone.
- Take missed calls in the app from call records.
- When the first engine takes apps, let the status say so, and let the pages go by that instead of `APPS` in `web/src/engine.ts`. An older engine may run beside newer pages.

## Voicemail

- Tell the app of a new message with a push. Apple allows the pushes that wake a phone only for calls, so this needs a second token.
- Greetings for a holiday that end by themselves.
- Offer other voices and languages for the prompts.
- Rescue what was recorded when the machine stops in the middle of a message.

## Server

- Build what backups and updates need from the server: a whole copy of the database while it runs, a check of a copy before it is used, and a list of problems with what to do about each. Watch the end of the certificate.
- Delete the kept entries of the engine's journal by age before the first release, because they say who called whom. Today only their number is limited. `RUSTERISK_CALLS_DAYS` has to hold for them as well, and not only for the history that is made from them. Calls to emergency services may stay longer, in the audit record.
- Never edit a migration once a site has run it. Add a new one.
- Start with a database in which a single row belongs to nothing any more, such as a recovery code without its account. Today the server stops and says to restore a backup, and `reset-account` stops as well. Calls go on meanwhile.
- Let the API list and delete an extension whose stored number is not valid.
- Document that pairing codes expire by the wall clock.
- Copy the audit record to a second place. Record changes of push target.
- Move to an SQLite library without RUSTSEC-2026-0459 before the first release, and remove it from `deny.toml`. This needs Rust 1.94 or newer.
- Update `webpki-roots` with every release. It is the list of authorities that the server trusts for Apple and Google, and is part of the program. With an old list, pushes stop when one of them changes its authority.

## Web pages and accounts

- Say how many recovery codes someone has left, and warn when few are. The API does not tell yet.
- Show accounts that are damaged, and let someone remove them. Today only the log tells of them while another account works.
- Mark accounts that were reset and wait to be set up again. The API lists them like any other.
- Show the address that desk phones have to use, beside their username and password.
- Let scripts of an administrator use the API once there is an account. For another system there will be connections, see [ARCHITECTURE.md](ARCHITECTURE.md).
- Tell another system of events with a signed request, so that it does not have to ask.
- Add accounts that can look but not change anything.
- Test the pages in Firefox and Safari on every change, and with a screen reader before the first release.
- Say to a screen reader what the box "Show only calls to emergency numbers" has changed on the page Activity.
- On the page Activity, mark each call that the line above the list means, so that nobody has to search for it under that day.
- When the front for web pages runs, run `web/browser/pages.mjs` through it, at an `https://` address with a name. Add what cannot be seen before: `Strict-Transport-Security`, a change from another address refused, and the limit for one address.
- Show on the page Account which setup codes are open, each with a button "Cancel". Today a code ends only when it is used, after 24 hours, or when whoever made it changes what they sign in with, and that ends their other sessions as well.
- Cover the recovery codes at the end of setting up when that session ends, like everything else that is shown once. The page has to ask for the session at once for that, without a change to what is behind the codes, and the focus needs a place to go after "Finish".
- Translate the pages.
