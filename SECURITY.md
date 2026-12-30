# Security

Rusterisk is a phone system. A hole in it can let somebody listen to calls, place calls that others pay for, or keep an office from calling for help. So we want to hear of every one, and before anybody else does.

## Where it stands

Rusterisk is in early development and is not for real calls yet. There is no release. Repairs go into `main`, and there are no older versions that we look after.

## Reporting a hole

**Do not say what the hole is in an issue, in a pull request or anywhere else in public before it is repaired.**

Report it in private on GitHub, with "Report a vulnerability". GitHub offers that for this repository where it shows its security advisories. Only you and the people who look after Rusterisk can read what you write there.

If that does not work for you, open an issue that says only that you have found a hole, and nothing about what it is or where. One of us will then open a private page for it on GitHub and invite you. Both ways need a GitHub account.

In the report, please say:

- what somebody can do who should not be able to, and what they need for it: a place on the office network, the password of a phone, an account, or nothing at all
- which part it is in, and the commit that you looked at
- how to see it, in steps, with the messages or the settings that it takes
- what you think would repair it, if you know

We will answer, say what we have found, and tell you when it is repaired. Rusterisk is a small project, so we promise no dates. When the repair is public, we name you as the one who found it, if you want that.

## What counts

Everything in this repository: the engine, the server, the program in front of them, the program for certificates, the web pages, the phone for a browser, the scripts for a host, and the files for an installation.

A hole in something that Rusterisk is built from belongs to the people who make that. Tell us as well if it can be used through Rusterisk.

## When you look for holes

- Try things on an installation of your own, and never on one that belongs to somebody else.
- Never dial an emergency number to try something, not even on your own line.
- Do not send calls to the lines of a real phone provider that you have no agreement with.

## What we do ourselves

[The security chapter of the architecture guide](docs/architecture/security.md) says what the first release will protect, against whom, and what it will not. Several of these limits are not built yet, and the [README](README.md#where-it-stands) says what works today. What either of them names as not built or not protected is known and needs no report.

Every parser of the engine and of the program in front that reads what comes from a network gets random input on every change. When a test of that kind fails on GitHub, what it found is encrypted, because it can be a hole that is still open.
