# Installing Rusterisk

**There is no installation yet. Do not use Rusterisk as the phone system of an office. No line to the outside has been tried with a real phone provider, so take it that nobody can call 000 or any other emergency number with it.**

The guide, the proxy and the command that stood here were written for an earlier design and could not work with the engine. They have been removed. In their place come:

- Containers for the engine and the server, and one small program of our own in Rust that encrypts the web pages and the connections of phones outside the office
- A guide for a machine in an office, and for one in a data centre. [A first one](../deploy/GUIDE.md) is written and not for use yet: nobody has gone through it on a real machine
- Backups that have been proven by restoring one

To try the engine with two softphones on your own computer, see "Try it" in the [README](../README.md#try-it).
