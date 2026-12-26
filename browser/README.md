# rusterisk-phone

A phone for the pages of another system. Somebody who is signed in to your platform makes and takes
calls through Rusterisk in the browser, with a headset, and your platform never hands out a password
of the phone system.

It is plain TypeScript without dependencies, under the licence of this repository (Apache-2.0). Your
system serves it to its own pages.

**Where it stands:** its tests run in Node, against a browser and an engine that are made up. And
two pages in Chrome call each other through the real server, front and call engine, on one machine,
see "In a real browser" below. Firefox and Safari have not been tried yet, and neither has a network
with a router between the browser and Rusterisk. The contract that it follows is in
[docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md), under "Calls in the browser" and "Other systems".

## How it fits together

1. An administrator of Rusterisk opens "Other systems" in its web pages, adds a connection for your
   system, and gets its secret. The secret is shown once. They also add the address that your pages
   are from, such as `https://app.example.com`.
2. Your server keeps the secret. No page ever sees it.
3. For each person who is to call in the browser, your server says so once, with
   `PUT /api/v1/extensions/{number}/browser`. An administrator can do the same on the page of the
   extension.
4. Before every connection, the page asks **your** server for a ticket. Your server knows who is
   asking, and gets the ticket with `POST /api/v1/extensions/{number}/browser/tickets`.
5. The page opens its connection to Rusterisk with that ticket. A ticket works once, for a minute.

So each new connection asks your system again whether this person may still call. When somebody
leaves, stop giving them tickets, and send `DELETE /api/v1/extensions/{number}/browser`: that closes
the page's connection and ends its calls.

## Your server: the route for tickets

Your server sends the secret as `Authorization: Bearer`, with no body, and passes the answer on to
the page as it is:

```json
{
  "ticket": "…",
  "expires_at": "2026-12-26T01:00:00Z",
  "ws_url": "wss://phones.example.com/ws",
  "device": "0123456789abcdef0123456789abcdef",
  "extension": "101",
  "name": "Anna"
}
```

In Rails, for example:

```ruby
# POST /phone/ticket
def create
  number = current_user.extension_number or return head(:forbidden)
  uri = URI("#{ENV.fetch('RUSTERISK_URL')}/api/v1/extensions/#{number}/browser/tickets")
  answer = Net::HTTP.post(uri, "", "Authorization" => "Bearer #{ENV.fetch('RUSTERISK_SECRET')}")
  response.headers["Retry-After"] = answer["Retry-After"] if answer["Retry-After"]
  render json: answer.body, status: answer.code.to_i
end
```

What this route has to take care of:

- **It needs the person's own session,** and it decides the extension itself. It never takes a
  number from the request.
- **It refuses requests from other pages:** a `POST` with your protection against forged requests,
  and only with `Sec-Fetch-Site: same-origin`.
- **It is never cached,** and a ticket is never written to a log.

| Answer of Rusterisk | Means |
|---|---|
| `409 no_browser` | Nobody has said that this person calls with a page. See step 3 |
| `404` | The extension is not one of your connection |
| `429 too_many_tickets` | More than 100 tickets in a minute. Try again after `Retry-After` |
| `503 engine_unreachable`, `503 ticket_refused` | The phone system cannot take it now. Try again after `Retry-After` |
| `401` | The secret is not valid, or the request comes from a network that the connection does not name |

The phone tries again by itself, more and more slowly, whenever it gets no ticket.

## The page

```ts
import { createPhone } from "./rusterisk-phone/index.js";

const phone = createPhone({
  // Before every connection.
  ticket: async () => {
    const answer = await fetch("/phone/ticket", { method: "POST", headers: { "X-CSRF-Token": token } });
    if (!answer.ok) throw new Error("There is no ticket.");
    return answer.json();
  },
  // Plays while a call waits. Without it, the page rings by itself.
  ringtone: "/sounds/ring.mp3",
});

phone.onChange((state) => draw(state));
// In a click, so that the browser asks for the microphone and lets sound play.
button.onclick = () => phone.start();
```

`phone.state` is `{ status, needs_click, extension, name, calls }`, and `onChange` tells each change.

| `status` | What to tell the person |
|---|---|
| `off` | Nothing yet. `start()` begins |
| `connecting` | It is connecting |
| `ready` | It can call, and it rings |
| `away` | It does not ring. `stop()` was called. A call that is up goes on |
| `elsewhere` | Another page of theirs is the phone now. A button with `start()` brings it back here |
| `no_microphone` | The browser gives it no microphone. Say how to allow it, then `start()` again |
| `network_blocked` | This network lets no sound through. Their other phones ring. `start()` tries again |
| `refused` | It gets no ticket, or the phone system does not take it. It keeps trying |

`needs_click` is true while the browser will not play sound until the person has clicked something.
Show a button then, and call `start()` in its click.

### Calls

```ts
const made = phone.call("0412 345 678");
if (made.type === "emergency") {
  // Nothing was sent.
}
```

**This phone cannot reach emergency services.** A number such as 000 or 112 is never sent, and
`call()` answers `{ type: "emergency" }`. The page has to say so at once, and that the person must
use a mobile phone or a desk phone. Say it near the keypad as well, before anybody needs it.
`isEmergency(dialled(text))` tells the same while somebody types.

A call in `state.calls` has:

| Field | |
|---|---|
| `id` | The page's own name for the call. It is there at once |
| `record` | Its name in the phone system, as soon as the engine has said it |
| `direction` | `in` or `out` |
| `number`, `name` | Whom it is with. `number` is empty for a caller who hides it |
| `state` | `calling`, `ringing`, `talking`, `held` or `ended` |
| `muted` | |
| `why` | Why it ended: `hung_up`, `ended`, `busy`, `no_answer`, `not_found`, `refused`, `limit`, `not_open`, `missed`, `elsewhere`, `transferred`, `no_sound` or `failed` |

A call that has ended stays in the list for four seconds, so that the page can say why. `limit`
means that a limit of the phone system is reached, `not_open` that this kind of number or its
country is closed, and `elsewhere` that another phone of the same person took the call.

| | |
|---|---|
| `answer(id)`, `hangUp(id)` | `hangUp` also declines a call that rings, and takes back one that nobody has answered |
| `mute(id, on)` | Nothing of the room goes out |
| `hold(id, on)` | The other side hears the music of the phone system |
| `keypad(id, "12#")` | Keys for a menu at the other end |
| `transfer(id, "102")` | Gives the call away without asking there first. If nobody takes it, it comes back as a new call |
| `transferTo(id, other)` | Joins two calls of this page, and leaves both |
| `devices()`, `use({ microphone, speaker, ringer })` | A headset for talking, and another speaker for ringing, where the browser can do that |
| `stop()` | Away. `start()` brings it back |

There can be four calls at once. A fifth caller hears that it is busy.

### What it does by itself

- It connects again after 1, 2, 5, 10, 30 and then every 60 seconds, each time with a new ticket,
  and at once when the browser says that the network is back.
- A call that is up lives through a new connection, and its sound then looks for a new way.
- Before it says that it can be rung, it calls the sound check of the phone system, `*99`, and
  hangs up as soon as sound has a way. Nobody hears that, and it is in no list of calls. If no sound
  has a way within ten seconds, the status becomes `network_blocked`, and callers reach another
  phone. It does that once for a network, and again when the browser says that the network is back.
- A call that is answered and gets no sound for ten seconds ends with `no_sound`. If the sound never
  came, the status becomes `network_blocked` and the phone stops ringing, so that callers reach
  another phone.
- When the page is closed or loaded again, it says goodbye, and its calls end.
- The newest page of a person is the phone. An older one becomes `elsewhere` as soon as it has no
  call any more.

## Where to put it

A script that gets into your page gets tickets as that person, and nothing in Rusterisk can tell the
difference. So:

- Give the phone **a window and an origin of its own,** without scripts from anybody else.
- Give that page **a strict content security policy.** `connect-src` names your own server and the
  `wss://` address of Rusterisk, and nothing else.
- Serve it over **HTTPS only.** A browser gives no microphone to anything else.
- Add exactly the origin of that page in "Other systems", and no wider one.

## Building and trying it

```sh
npm ci
npm run build   # dist/: index.js, phone.js, sip.js, and their types
npm test        # in Node, against a made-up browser and engine
npm run check
npm run lint
```

It needs a browser with WebSocket and WebRTC. The sound is G.711, which every such browser has.

## In a real browser

The job "A phone in a real browser" in `.github/workflows/test.yml` starts the real server, the front
for pages and the call engine in containers, and `real/phone.mjs` plays the other system: it sets up
an account, adds the address of its pages and a connection, lets three people call in the browser,
and serves a page with this script and a strict content security policy. Then two pages in Chrome
become phones, and each has heard the tone of the sound check before it says that it is here. One
calls the other, who answers, and each hears the other: sound is counted in both ways, and it is
G.711. They hold the call and go on, and hang up. A call is refused. 000 is not dialled. A third
page becomes a phone, one of the two gives its call to it without asking first, and those two hear
each other. A page calls somebody who has no phone, leaves a message, and ends it with the hash key.
A newer page takes the place of an older one, and a page that goes away ends its call. Anything that
Chrome complains about in its console fails the run.

The same job has a third page, `real/app.js`, which stands for a mobile app. It does not use this
script: it uses JsSIP, as an app would. `real/phone.mjs` pairs it as a phone of somebody who also has
a page, and passes its connection on with the connection key, which a page in a browser cannot send
itself. The app signs in, rings beside the page of its person, answers, holds the call and goes on,
asks for a new way for its sound as after a change of network, hangs up, and calls a page. Sound is
counted in both ways each time.

What that does not show: the microphone is one that Chrome makes up, browser and engine are on one
machine, and Chrome is told to take a certificate that nobody has signed. A transfer after asking
first is tried only against the made-up engine so far, and so is every key but the hash key. The
page that stands for an app is no mobile phone: nothing wakes it, and its network never changes.

## What is not there yet

- **A check of the sound before signing in.** Until the engine has it, a network that lets no sound
  through shows itself with the first call, as described above.
- **A try in Firefox and Safari, with a real headset, and over a network with a router in it.**
- **Events and the history of calls for your server.** They are planned, see "Other systems" in the
  contract.
