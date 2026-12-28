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

**When somebody signs out of your system,** end the phone as well. A ticket is asked for only when
a connection is opened, and a connection that is open stays for up to 12 hours, and for as long as
a call is up. So the page calls `phone.stop()` and closes the window of the phone when the person
signs out (a `BroadcastChannel` tells it from your other windows), and when your server ends a
session itself, it sends `DELETE /api/v1/extensions/{number}/browser` and then `PUT` again. A
sign-out that does neither leaves a phone that rings and dials as that person, on a computer that
somebody else may sit at next.

**When a number goes to another of your people,** send
`POST /api/v1/extensions/{number}/new-person` with `{"name":"…"}` first, and then step 3 again for
the new person. That takes away what was the person's before: the page, the messages and where
mail about them went. Never give a number to somebody else in your own records alone, or the new
person hears what was said to the one before. A connection can do this 20 times in 24 hours. A
request that is refused counts as well, so do not try again in a loop.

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
- **It gives one person a few tickets a minute, and no more.** All your people share the 100 of
  your connection, so one page that asks again and again would keep everybody else from
  connecting.

Have the administrator name the networks of your server when the connection is made (step 1).
The secret then works from nowhere else.

| Answer of Rusterisk | Means |
|---|---|
| `409 no_browser` | Nobody has said that this person calls with a page. See step 3 |
| `404` | The extension is not one of your connection |
| `429 too_many_tickets` | More than 100 tickets in a minute. Try again after `Retry-After` |
| `503 engine_unreachable`, `503 ticket_refused` | The phone system cannot take it now. Try again after `Retry-After` |
| `401` | The secret is not valid, or the request comes from a network that the connection does not name |

The phone tries again by itself, more and more slowly, whenever it gets no ticket.

## Your server: voicemail for your people

If the administrator ticked "Its people hear their voicemail there" when the connection was made,
your server can fetch the messages of your people, and your own page plays them from your own
server. That choice cannot be added to a connection later, and such a connection works only from
the networks that it names. Your pages never talk to Rusterisk for this, and never see its address
or the secret.

| Your server asks | For |
|---|---|
| `GET /api/v1/extensions/{number}/voicemail/messages` | The messages of this person, newest first |
| `GET /api/v1/extensions/{number}/voicemail/messages/{id}/audio` | The recording. Pass `Range` on |
| `PUT /api/v1/extensions/{number}/voicemail/messages/{id}/heard` | Once the person has started to play it |
| `DELETE /api/v1/extensions/{number}/voicemail/messages/{id}` | When the person has asked for it |

```json
{"messages":[{"id":"5f0c6d1e2b3a49788796a5b4c3d2e1f0","left_at":"2027-01-31T09:30:00Z",
  "seconds":42,"from":{"number":"0412345678","name":null},"heard":false,
  "delete_on":"2027-05-01"}]}
```

- `id` is 32 digits and small letters from `a` to `f`. `left_at` is UTC. `delete_on` is the day at
  the site of the phone system on which the message goes at the latest.
- `from.number` is what the caller's network sent: it can be missing, and anybody can fake it.
  `from.name` is there only for a phone of the same phone system. Show both as text, never as HTML.
- A recording is WAV with 16 bits, 8 kHz and one channel, 2.9 MB at the most.
- `GET /api/v1/extensions` has `new_messages` for each of your extensions whose person calls with
  a page. Use that one request for the numbers beside your people's names: ask it once for all of
  them, keep the answer on your server for half a minute or longer, and never ask it for each page
  view. It is counted together with the tickets (600 requests in a minute), so asking it too often
  can keep a colleague's phone from connecting. Ask for a list when somebody opens their messages,
  and never for each person on a timer.
- The list is the whole mailbox in one answer, 100 messages at the most. `seconds` is how long the
  recording is. `heard` goes one way: nothing marks a message as not heard again.

In Rails, for example:

```ruby
class VoicemailController < ApplicationController
  ID = /\A[0-9a-f]{32}\z/
  PASSED_ON = %w[200 204 206 404 416 429].freeze

  # GET /phone/voicemail
  def index
    pass_on rusterisk(Net::HTTP::Get, "")
  end

  # GET /phone/voicemail/:id/audio
  def audio
    answer = rusterisk(Net::HTTP::Get, "/#{id}/audio", request.headers["Range"])
    return pass_on(answer) unless %w[200 206].include?(answer.code)
    %w[Content-Range Accept-Ranges].each { |name| response.headers[name] = answer[name] if answer[name] }
    response.headers["Cache-Control"] = "private, no-store"
    response.headers["X-Content-Type-Options"] = "nosniff"
    response.headers["Cross-Origin-Resource-Policy"] = "same-origin"
    send_data answer.body, type: "audio/wav", disposition: "inline", status: answer.code.to_i
  end

  # PUT /phone/voicemail/:id/heard
  def heard
    pass_on rusterisk(Net::HTTP::Put, "/#{id}/heard")
  end

  # DELETE /phone/voicemail/:id
  def destroy
    pass_on rusterisk(Net::HTTP::Delete, "/#{id}")
  end

  private

  # Only what looks like an ID ever becomes part of an address.
  def id
    params[:id].to_s[ID] or raise ActionController::RoutingError, "Not Found"
  end

  def rusterisk(verb, rest, range = nil)
    number = current_user.extension_number or raise ActionController::RoutingError, "Not Found"
    uri = URI("#{ENV.fetch('RUSTERISK_URL')}/api/v1/extensions/#{number}/voicemail/messages#{rest}")
    request = verb.new(uri, "Authorization" => "Bearer #{ENV.fetch('RUSTERISK_SECRET')}")
    request["Range"] = range if range
    Net::HTTP.start(uri.host, uri.port, use_ssl: true, open_timeout: 5, read_timeout: 20) do |http|
      http.request(request)
    end
  end

  # Every other answer is about your system and not about your user, so the page learns nothing
  # of it.
  def pass_on(answer)
    response.headers["Cache-Control"] = "private, no-store"
    unless PASSED_ON.include?(answer.code)
      Rails.logger.warn("Rusterisk answered #{answer.code}")
      return render json: { error: "phone_system" }, status: :bad_gateway
    end
    response.headers["Retry-After"] = answer["Retry-After"] if answer["Retry-After"]
    render json: answer.body.presence || "{}", status: answer.code.to_i
  end
end
```

What these routes have to take care of:

- **They need the person's own session,** and decide the extension themselves, at every request.
  The field that says which extension a user has is not one that users can change.
- **Only an ID becomes part of the address.** A page can send anything as `:id`. Text such as
  `../../102/voicemail/messages/…` in an address would lead to a colleague's messages wherever a
  client or a proxy tidies paths. Rusterisk answers `404` to a message that is not under the
  number in the address, so with the check above a page cannot reach anybody else's.
- **They refuse requests from other pages:** changes only with your protection against forged
  requests, and marking or deleting never with `GET`.
- **Nothing is kept:** no cache, no copy on a disk, a CDN or an object store, no body in a log, and
  never the `Authorization` header in a log. Check the certificate of Rusterisk, and follow no
  redirect.
- **Pass back only what the example passes back.** The other headers of Rusterisk are meant for
  itself, and so is every answer that the example turns into a `502`: it is about your system,
  such as its secret, and your users have no use for it. Pass `Range` on, but never `If-Range`.
- **Limit each of your users.** The 300 requests in a minute and the ten recordings are for your
  whole connection. Without a limit of your own for each user, such as 30 requests in a minute and
  two recordings at once, one page can keep all colleagues from their messages.
- **Play them on the page of the phone,** or on one that is as strict: any script on that page can
  hear what the person hears.
- **Write down who listened.** The record of Rusterisk names your connection and the extension, and
  not your user. That also goes for your own staff when they act as a user.
- **Ask before deleting.** A message that is deleted is gone everywhere, also in the app and for a link in a mail.

| Answer of Rusterisk | Means |
|---|---|
| `404 message_not_found` | The message is gone, or is not one of this number. Show the list again. For `DELETE` it is done |
| `404 not_found` | The extension is not one of your connection |
| `409 no_browser` | Nobody has said that this person calls with a page, or the number has gone to a new person. Do not answer this with `PUT …/browser` by itself: see "When a number goes to another of your people" |
| `403 no_right` | The connection was made without voicemail. An administrator makes a new one |
| `416` | The player asked for a part behind the end. Pass it on |
| `429` | More than 5 requests about messages at once or 300 in a minute, or more than 10 recordings on their way. Wait as `Retry-After` says and try once more: a player does not try again by itself. A recording that is being sent is not one of the 5 |
| `503 recording_unavailable` | The recording cannot be read now. Try again after `Retry-After` |
| `401` | The secret is not valid, or the request comes from a network that the connection does not name |

What people ask about the four routes above is counted apart from tickets, so nobody who listens
keeps a colleague's phone from connecting.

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
| `no_microphone` | The browser gives it no microphone, or the microphone has gone, such as a headset that was pulled out. It does not ring, and a call that rang in that moment ends as `missed`, so that another phone of the person or the mailbox takes it. A call that is up is heard again once `use({ microphone })` or `start()` has opened a microphone. Say how to allow it, then `start()` again |
| `network_blocked` | This network lets no sound through. Their other phones ring. `start()` tries again |
| `refused` | It gets no ticket, or the phone system does not take it. It keeps trying |

`needs_click` is true while the browser will not play sound until the person has clicked something.
Show a button then, and call `start()` in its click.

The browser shows its sign for the microphone for as long as the phone can ring or a call is up,
also while nobody talks. With `away`, `elsewhere` and `network_blocked` the phone gives the
microphone back as soon as its last call is over, and `start()` opens it again. With `refused`, and
while it connects again after a lost connection, the phone cannot ring and keeps the microphone all
the same: it may ring again at any moment, and the browser may ask the person before it opens a
microphone anew. `stop()` gives it back. Tell your people, so that the sign means something to them.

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
| `chosen` | What was chosen with `use()` and still holds |
| `stop()` | Away. `start()` brings it back |

There can be four calls at once. A fifth caller hears that it is busy.

**One microphone, one conversation.** The person talks in one call at a time. `answer()` and
`call()` make every other call wait from that moment: it becomes `held`, nothing of the room goes to
it, and it is not heard. The phone system plays its music to it. If the phone system refuses that,
the call waits all the same, and only the music is missing. `hold(id, false)` does the same once the
phone system has agreed to take the call back: until then that call still waits and the other one
still talks, and if the phone system refuses, nothing changes and `hold` rejects. Before somebody has
answered, a call that the page makes carries nothing of the room either. A call that is answered
while the person talks in another one again begins as `held`. `hold(id, false)` takes a call back,
and `transferTo(id, other)` joins the one that waits with the one in which the person has asked.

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
- A later call without sound ends alone, with `no_sound`, as long as sound has got through on this
  network before or another call still has its sound.
- Every 25 seconds, and when the person looks at the page again or the browser says that the
  network is back, it asks the phone system whether it is still there. Without a reply in five
  seconds it opens a new connection. So a laptop that has slept is rung again soon after it wakes.
- A call that the person ends while there is no connection is ended at the phone system on the
  next connection, for up to a minute, also when the phone is `away`.
- When the page is closed or loaded again, it says goodbye, and its calls end.
- The newest page of a person is the phone. An older one becomes `elsewhere` as soon as it has no
  call any more.

### What your page has to do

- **A listener of `onChange` should not throw.** If it does, the phone goes on, the listeners
  after it are still told, and the error is written to the console.
- **Catch what the phone refuses.** `call()` throws at once when the number cannot be dialled, the
  phone is not connected or there are four calls already. `hold()`, `transfer()` and
  `transferTo()` reject when the phone system refuses, and the call stays as it was. `keypad()`
  throws when the call cannot send keys now, such as one that still rings. `use()` rejects when
  the browser does not open the microphone that was chosen, and the phone stays with the one that
  it has. Tell the person, and leave the page as it is.
- **`start()` takes another microphone when the one that was chosen cannot be opened,** such as a
  headset that is not plugged in today, and forgets that choice. `chosen` has no microphone then.
  Look at it when the status becomes `ready`, and tell the person which microphone they talk into.
- **Your route for tickets has 15 seconds.** After that the phone takes it as no ticket, and asks
  again later.
- **`number` and `name` of a call come from outside.** Write them as text, never as HTML.
- **Do not call `start()` by yourself when the status becomes `elsewhere`.** Two tabs that both do
  that take the phone from each other without end. Show a button, and let the person choose.
- **Speakers.** Firefox names speakers only after a prompt of its own, which this phone does not
  open, so `devices()` can come back without any there. The sound then plays where the browser
  plays everything else.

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

- **A try in Firefox and Safari, with a real headset, and over a network with a router in it.**
- **Events and the history of calls for your server.** They are planned, see "Other systems" in the
  contract. So nothing tells your server that a message was left: it asks.
- **Hearing voicemail in Firefox and Safari.** The recordings are plain WAV files, which browsers
  play, but only the answers of the server have been tried, and no player in a real browser.
