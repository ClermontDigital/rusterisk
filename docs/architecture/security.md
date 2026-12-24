# Security

> This page shows the first release as it will be. Several of these limits are not built yet, so do not let strangers reach the engine as it is now. The [README](../../README.md) says what works today.

A phone system is attacked for three reasons: to make calls that someone else pays for, to listen, and to stop it from working. This page shows where strangers can reach Rusterisk and what stops them. [ARCHITECTURE.md](../ARCHITECTURE.md) has the exact rules.

## The borders

```mermaid
flowchart LR
    subgraph internet["Internet: trusts nobody"]
        stranger["Anyone"]
        apps["Mobile apps,<br/>pages that call"]
        away["Desk phones outside"]
        provider["Phone providers"]
    end
    subgraph office["Office network: must sign in"]
        desk["Desk phones"]
    end
    subgraph machine["The machine"]
        proxy["proxy"]
        server["server"]
        engine["engine"]
    end

    stranger -->|"TCP 443"| proxy
    apps -->|"TCP 443"| proxy
    apps -->|"UDP 3478, encrypted sound"| engine
    away -->|"TCP 5061"| proxy
    away -->|"UDP 10000 to 10519,<br/>encrypted sound"| engine
    provider -->|"its own port,<br/>only from its networks"| engine
    desk -->|"UDP 5060 and sound"| engine
    proxy -->|"pages"| server
    proxy -->|"ws.sock and phones.sock,<br/>only the proxy"| engine
    server -->|"engine.sock, only the server"| engine
```

The office router forwards two ports to the machine for apps, and TCP 5061 and the ports for sound for desk phones outside. If nothing is used outside, it forwards none at all.

## Each door, and who stands in it

| Door | Who may use it | What stops everyone else |
|---|---|---|
| TCP 443, pages | Accounts with a password and an authenticator code | No default account. Wrong attempts slow down further ones |
| TCP 443, apps | Phones that were paired | A key of 256 bits, checked before any SIP is read. The connection can then sign in only as that phone |
| TCP 443, pages that call | People that another system has signed in | A ticket for each connection. It works once and for a minute, and only from pages that an administrator has named |
| TCP 443, the server of another system | Connections that an administrator has made | A secret of 256 bits. It reaches only its own extensions, cannot dial, and can be taken back |
| UDP 3478, sound of apps and browsers | Those that are in a call | A packet counts only if it is signed with the password of an open call |
| TCP 5061, desk phones outside | Desk phones of the site | TLS, in a proxy of its own that reads no SIP. Each sign-in and each call is challenged, and holds only for its connection. Until then every request but a call to 000 gets the same answer. Strangers have a few places of their own, for 5 seconds each |
| UDP 10000 to 10519, sound of desk phones outside | Those that are in a call | A packet counts only if it is signed with the key of an open call. Only a call to 000 may be without a key, and then only the address of the phone's connection counts |
| UDP 5060, desk phones | Phones on local networks | Others are dropped unread. Each sign-in and each call is challenged. Passwords are random and never chosen by people |
| The port of a trunk | That provider's networks | Others are dropped. A call from there reaches only what the site says for its number, and never another line, except a number that the owner has chosen for calls that no phone takes |
| `engine.sock` | The server | The kernel says which user is on the other end |
| `ws.sock`, `phones.sock` | The proxy, each its own | The same |

## Rules that hold everywhere

**Measure first, then read, then remember.** The size of a message, its sender and the limits are checked before the parser sees it. The engine keeps nothing about a sender on UDP who has not answered a challenge. So a flood of messages costs time, and no memory.

**An address has to be proven.** Sound goes only where a phone has shown that it is. Otherwise, a forged message could aim our packets at someone else.

**Knowing a call is no right to change it.** The identifiers of a call are visible in many places. A request to end, hold or transfer it must come from the address or the connection of the phone that is in it, or be signed with its password. Phones behind one shared address are not told apart. There, only the random identifiers of the call protect it.

**A caller number proves nothing.** Anyone can send any number. No rule gives a caller more because of it.

**Text from outside stays text.** It never becomes a file name, a command, a rule or a raw line in a log. Files of messages have random names.

**Secrets do not print.** Passwords and keys have types that show `(hidden)` in a log. Those that only need to be compared are stored hashed. For desk phones this has a limit: SIP needs a digest of the password that is enough to sign in, so it is as secret as the password itself.

## If one part is taken over

| Part | What the attacker has | What they still do not have |
|---|---|---|
| The proxy | The certificate, and everything that passes through: pages, passwords and session cookies while people use them, and the SIP and keys of apps. With those they can also get into the sound of app calls | The database, the voicemail folder, calls between desk phones |
| The server | The database, the recordings, the keys for mail and pushes, and the site: they can add a phone and call as an extension, or have messages deleted. They can also raise every limit, so only the one at the provider holds | A shell on the engine, or the sound of calls. The engine still refuses what a site may not contain |
| The engine | Calls, their sound, and recordings | Accounts, mail and push keys |
| The proxy for desk phones outside | Its certificate, their SIP and the keys of their sound. With those they can listen to these phones, speak in their place, transfer their calls to whatever the phone may call, call 000, and keep the phones from calling | Passwords, the web pages, calls of phones on local networks, and calls to any other number of their own choice, because the phone signs for each number |
| A desk phone's password | That phone's calls, from the local network, and from anywhere if port 5061 is used | Other extensions, and the web pages |
| Another system | The browsers and apps of its own extensions: it can call as them, up to their limits, and read their calls | Accounts, lines, limits, other extensions, and calls to 000 |
| A page of another system | The person who is signed in there, for as long as that page is open | The secret of the connection, and any other person |
| A snapshot of the whole disk | Everything, also the key for the secrets of authenticators | Nothing. Whoever can read snapshots has to be trusted like an administrator |
| A stolen mobile | Its extension, until the phone is removed on the web pages. That ends its calls within seconds | Other extensions, and the web pages |

Every container runs without root and without extra rights, on a read-only file system and with a memory limit. The Docker socket is never mounted.

## Calls that cost money

- The site says which kinds of number can be called: landlines, mobiles, 13 and 1300, 1800. All others are refused.
- Countries are closed until an administrator opens them one by one. A table in the program knows which numbers belong to them, from the lists of those who hand the numbers out. What is not in the table is closed, and so are satellite and premium numbers. No setting opens those.
- The site, each line and each extension have a limit for the minutes of 24 hours, and calls overseas have one of their own. A mail says when 80 percent are used up. The highest limit is in the settings of the machine, and no page can change it.
- A phone can have only a few calls to the outside at once, and every call has a longest time.
- The limit that holds after a break-in is the one at the provider. Ask for one there.
- Phones cannot forward calls by themselves, and a transfer can never do more than the phone that makes it.

## Emergency calls are the exception

000 has to work even when something is wrong with a phone. So a phone on a **local network** may call it even if its sign-in fails. To do so, it has to answer one challenge, which proves its address. From outside an address proves nothing. There the phone has to give the name of a desk phone of the site, which is long and random. The number of such calls is limited, so that nobody can use up the lines that are kept for people who need them. The owner of a site can switch this off. **Planned:** while `devices.json` is missing or cannot be read and the site is from the disk, they always can, because no phone can sign in then. In that state a phone from another network cannot call 000 at all, not even one with an encrypted connection: the engine cannot tell it from a stranger.

## What this does not protect

- **The sound of desk phones on a local network is not encrypted.** Whoever can listen on the office network can hear it, and whoever can forge addresses there can disturb a call or insert sound. Use a network of its own for phones. Desk phones outside encrypt their sound, or come through a VPN.
- **Encryption ends at the engine.** What goes on to a provider is not encrypted.
- **A desk phone that does not check certificates** talks to whoever takes our place on the way. Some makers leave that check off, so switch it on.
- **An administrator can get at messages,** by pairing a phone with an extension or changing its mail address. Both are in the audit record.
- **A backup contains everything,** also what was deleted since. It is encrypted to a key that is not on the machine. Look after that key. If port 5061 is used, what a backup has of the password of a desk phone is enough to sign in from anywhere.

## For those who write code

- Our crates contain no `unsafe` code. Indexing, `unwrap` and overflow in release builds are caught by the compiler, by lints or by a check at run time.
- Every parser gets random input in its tests, and is fuzzed for a day before the first release.
- Every limit is in `crates/types/src/limits.rs`.
- Each dependency is pinned, has a licence that suits Apache-2.0, and is checked for known faults in CI.
- Each stage is reviewed twice, by peers and for security, and the reviewers check the fixes.
