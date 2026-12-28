import assert from "node:assert/strict";
import { test } from "node:test";
import { branchOf, header, replyTo, tagOf } from "../src/sip.ts";
import { alone, BEN, cancel, DEVICE, ENGINE, invite, Page, settled } from "./world.ts";

const HIDDEN = '"Anonymous" <sip:anonymous@anonymous.invalid>;tag=their';
const OTHER_PHONE: [string, string] = ["Reason", 'SIP;cause=200;text="Call completed elsewhere"'];

/** The name of a call that the page has just made. */
function made(page: Page, number: string): string {
  const call = page.phone.call(number);
  assert.equal(call.type, "call");
  return call.type === "call" ? call.id : "";
}

const stateOf = (page: Page, id: string) => [page.shows(id).state, page.shows(id).why];

// --- Signing in ---

test("it asks for a ticket, opens the connection with it and signs in as the device of the ticket", async () => {
  const page = await Page.ready();
  assert.equal(page.tickets, 1);
  assert.equal(page.socket.url, "wss://phones.example/ws");
  assert.deepEqual(page.socket.protocols, ["sip", "rusterisk.ticket.ticket-1"]);
  const register = page.sent("REGISTER");
  const who = `<sip:${DEVICE}@rusterisk.invalid>`;
  assert.equal(register.uri, "sip:rusterisk.invalid");
  assert.match(header(register, "From") ?? "", new RegExp(`^${who};tag=\\w+$`));
  assert.equal(header(register, "To"), who);
  assert.match(header(register, "Via") ?? "", /^SIP\/2\.0\/WSS \w+\.invalid;branch=z9hG4bK\w+$/);
  const contact = new RegExp(`^<sip:${DEVICE}@\\w+\\.invalid;transport=ws>$`);
  assert.match(header(register, "Contact") ?? "", contact);
  assert.equal(header(register, "Expires"), "3600");
  const { extension, name, calls, needs_click } = page.phone.state;
  assert.deepEqual([extension, name, calls, needs_click], ["101", "Anna", [], false]);
});

test("whoever listens hears each change, until it stops listening", async () => {
  const page = new Page();
  const heard: string[] = [];
  const stop = page.phone.onChange(({ status }) => heard.push(status));
  const [starting, again] = [page.phone.start(), page.phone.start()];
  await page.connects();
  await Promise.all([starting, again]);
  stop();
  page.phone.stop();
  assert.deepEqual([...new Set(heard)], ["connecting", "ready"]);
  // Two clicks are one person, one microphone and one ticket.
  assert.deepEqual([page.tickets, page.microphones.length, page.sockets.length], [1, 1, 1]);
});

test("without a microphone it does not connect", async () => {
  const page = new Page();
  page.hasMicrophone = false;
  await page.phone.start();
  assert.deepEqual([page.status, page.tickets], ["no_microphone", 0]);
  page.hasMicrophone = true;
  const starting = page.phone.start();
  await page.connects();
  await starting;
  assert.equal(page.status, "ready");
});

test("a ticket that the other system does not give, or that is none, opens nothing", async () => {
  for (const answer of [
    async () => Promise.reject(new Error("This person may not call.")),
    async () => ({ error: "no" }),
    async () => ({ ...new Page().ticket(), device: "a b" }),
    async () => ({ ...new Page().ticket(), ticket: "one\r\ntwo" }),
  ]) {
    const page = new Page();
    page.server = answer;
    await page.phone.start();
    assert.deepEqual([page.status, page.sockets.length], ["refused", 0]);
    // It asks again later, and the other system may have changed its mind.
    page.server = async () => page.ticket();
    await page.passes(1_000);
    await page.connects();
    assert.deepEqual([page.status, page.tickets], ["ready", 2]);
  }
});

test("a server of the page that never answers is given up and asked again", async () => {
  const page = new Page();
  page.server = () => new Promise(() => {});
  const starting = page.phone.start();
  await settled();
  assert.deepEqual([page.status, page.tickets], ["connecting", 1]);
  await page.passes(15_000);
  await starting;
  assert.deepEqual([page.status, page.sockets.length], ["refused", 0]);
  page.server = async () => page.ticket();
  await page.passes(1_000);
  await page.connects();
  assert.deepEqual([page.status, page.tickets], ["ready", 2]);
});

test("connections that never open are tried again more and more slowly, and then it says refused", async () => {
  const page = new Page();
  const starting = page.phone.start();
  await settled();
  page.socket.drops();
  await page.passes(1_000);
  page.socket.drops();
  assert.equal(page.status, "connecting");
  await page.passes(2_000);
  page.socket.drops();
  await starting;
  assert.deepEqual([page.status, page.tickets], ["refused", 3]);
  await page.passes(4_999);
  assert.equal(page.tickets, 3);
  await page.passes(1);
  assert.equal(page.tickets, 4);
  await page.connects();
  assert.equal(page.status, "ready");
});

test("an engine that does not answer or does not take the page is left and tried again", async () => {
  const page = new Page();
  void page.phone.start();
  await page.opens();
  // First the sound check, which tells it nothing, and then it tries to sign in.
  await page.passes(10_000 + 31_999);
  assert.equal(page.socket.closedWith, null);
  await page.passes(1);
  assert.deepEqual(
    [page.socket.closedWith, page.sockets.length, page.status],
    [1000, 1, "connecting"],
  );
  await page.passes(1_000);
  await page.opens();
  await page.answers("INVITE", 403);
  await page.answers("REGISTER", 403);
  assert.deepEqual([page.socket.closedWith, page.sockets.length], [1000, 2]);
  await page.passes(2_000);
  await page.connects();
  assert.equal(page.status, "ready");
});

test("a connection that is lost comes back with a new ticket", async () => {
  const page = await Page.ready();
  page.socket.drops();
  assert.equal(page.status, "connecting");
  await page.passes(999);
  assert.equal(page.sockets.length, 1);
  await page.passes(1);
  assert.deepEqual(page.socket.protocols, ["sip", "rusterisk.ticket.ticket-2"]);
  await page.connects();
  assert.equal(page.status, "ready");
  // When the browser says that the network is back, it does not wait.
  page.socket.drops();
  page.isOnline();
  await settled();
  assert.equal(page.tickets, 3);
});

test("a newer page of the same person takes over, and this one stays away until it is started", async () => {
  const page = await Page.ready();
  page.socket.drops(4001);
  assert.equal(page.status, "elsewhere");
  await page.passes(120_000);
  assert.deepEqual([page.sockets.length, page.tickets], [1, 1]);
  const starting = page.phone.start();
  await page.connects();
  await starting;
  assert.deepEqual([page.status, page.tickets], ["ready", 2]);
});

test("a phone that is stopped says so, and leaves once nothing is left to say", async () => {
  const page = await Page.ready();
  page.phone.stop();
  assert.equal(page.status, "away");
  assert.equal(header(page.sent("REGISTER"), "Expires"), "0");
  assert.equal(header(page.sent("REGISTER"), "CSeq"), "2 REGISTER");
  // Until the engine knows, a call may still come, and it does not ring here.
  page.socket.says(invite("c1", BEN));
  await settled();
  assert.equal(header(page.replied(480), "Call-ID"), "c1");
  assert.equal(page.socket.closedWith, null);
  await page.answers("REGISTER", 200);
  assert.equal(page.socket.closedWith, 4000);
  await page.passes(120_000);
  assert.equal(page.sockets.length, 1);
});

test("a phone that is stopped and started at once is ready only when the engine knows it", async () => {
  const page = await Page.ready();
  page.phone.stop();
  const away = page.sent("REGISTER");
  const starting = page.phone.start();
  await settled();
  assert.equal(header(page.sent("REGISTER"), "Expires"), "3600");
  page.socket.says(replyTo(away, 200, "OK", null));
  await settled();
  assert.deepEqual([page.status, page.socket.closedWith], ["connecting", null]);
  await page.answers("REGISTER", 200);
  await starting;
  assert.equal(page.status, "ready");
});

test("a call that is up goes on when the phone is stopped, and the page leaves after it", async () => {
  const page = await Page.ready();
  const id = await page.talksTo("102");
  page.phone.stop();
  await page.answers("REGISTER", 200);
  assert.deepEqual([page.socket.closedWith, page.shows(id).state], [null, "talking"]);
  page.phone.hangUp(id);
  assert.equal(page.socket.closedWith, null);
  await page.answers("BYE", 200);
  assert.equal(page.socket.closedWith, 4000);
});

test("a listener that throws keeps nothing from happening", async () => {
  const page = await Page.ready();
  const id = await page.isCalled();
  const complaints: unknown[] = [];
  const usual = console.error;
  console.error = (...said: unknown[]) => complaints.push(said);
  const heard: string[] = [];
  page.phone.onChange(() => {
    throw new Error("The page cannot draw this.");
  });
  page.phone.onChange(({ status }) => heard.push(status));
  try {
    page.socket.drops();
    // The call that rang is over, and the phone looks for its engine again.
    assert.deepEqual(stateOf(page, id), ["ended", "failed"]);
    assert.equal(page.status, "connecting");
    await page.passes(1_000);
    await page.connects();
    assert.equal(page.status, "ready");
    // The call leaves the list when its time is up.
    await page.passes(4_000);
    assert.deepEqual(page.phone.state.calls, []);
  } finally {
    console.error = usual;
  }
  // Whoever listens after it has heard everything, and somebody can read what went wrong.
  assert.deepEqual([...new Set(heard)], ["ready", "connecting"]);
  assert.equal(heard.at(-1), "ready");
  assert.ok(complaints.length >= 3);
});

test("a connection on which nobody answers any more is replaced", async () => {
  const page = await Page.ready();
  // It asks now and then. An engine that answers changes nothing.
  await page.passes(24_999);
  assert.equal(page.socket.looks.length, 0);
  await page.passes(1);
  const [look] = page.socket.looks;
  assert.ok(look);
  assert.deepEqual([look.uri, header(look, "CSeq")], ["sip:rusterisk.invalid", "1 OPTIONS"]);
  assert.equal(tagOf(header(look, "To") ?? ""), undefined);
  await page.passes(50_000);
  assert.deepEqual([page.socket.looks.length, page.status, page.sockets.length], [3, "ready", 1]);

  // The machine sleeps and the engine closes its end. The browser still shows the connection
  // as open. When the person looks at the page again, it asks at once.
  page.socket.isDead = true;
  page.isShown();
  page.isShown();
  await page.passes(4_999);
  assert.deepEqual(
    [page.socket.looks.length, page.status, page.socket.closedWith],
    [4, "ready", null],
  );
  await page.passes(1);
  const dead = page.socket;
  assert.deepEqual([page.status, dead.closedWith], ["connecting", 1000]);
  await page.passes(1_000);
  await page.connects();
  assert.deepEqual([page.status, page.sockets.length, page.tickets], ["ready", 2, 2]);
  // Only the new connection is asked from then on, and one question at a time.
  await page.passes(25_000);
  assert.deepEqual([dead.looks.length, page.socket.looks.length], [4, 1]);

  // The browser says that the network is back while the connection is there: it asks as well.
  page.isOnline();
  await settled();
  assert.equal(page.socket.looks.length, 2);
  // Without a connection, a look at the page is a reason to try at once.
  page.socket.drops();
  page.isShown();
  await settled();
  assert.equal(page.tickets, 3);
  await page.connects();

  // A page that has left asks nobody.
  page.phone.stop();
  await page.answers("REGISTER", 200);
  const asked = page.socket.looks.length;
  await page.passes(120_000);
  assert.deepEqual([page.socket.looks.length, page.socket.closedWith], [asked, 4000]);
});

test("a page that is closed says goodbye", async () => {
  const page = await Page.ready();
  page.isClosed();
  assert.equal(page.socket.closedWith, 4000);
});

// --- Calls out ---

test("a call out rings, is answered, and is ended by the page", async () => {
  const page = await Page.ready();
  const id = made(page, "(07) 3123 4567");
  await settled();
  const sent = page.sent("INVITE");
  assert.equal(sent.uri, "sip:0731234567@rusterisk.invalid");
  assert.equal(header(sent, "To"), "<sip:0731234567@rusterisk.invalid>");
  const ours = new RegExp(`^<sip:${DEVICE}@rusterisk.invalid>;tag=\\w+$`);
  assert.match(header(sent, "From") ?? "", ours);
  assert.equal(header(sent, "Content-Type"), "application/sdp");
  assert.equal(sent.body, "offer 1, sendrecv");
  // Only what the engine carries, and what it likes best first.
  assert.deepEqual(
    page.peer.sound.preferred.map(({ mimeType }) => mimeType),
    ["audio/PCMA", "audio/PCMU", "audio/telephone-event"],
  );
  assert.deepEqual(stateOf(page, id), ["calling", null]);

  await page.answers("INVITE", 100);
  assert.equal(page.shows(id).state, "calling");
  await page.answers("INVITE", 183, [["X-Rusterisk-Call", "r-77"]], "their early sound");
  assert.deepEqual([page.shows(id).state, page.shows(id).record], ["ringing", "r-77"]);
  assert.deepEqual(page.peer.remote, [{ type: "pranswer", sdp: "their early sound" }]);
  await page.answers("INVITE", 200, [["Contact", ENGINE]], "their answer");
  assert.equal(page.shows(id).state, "talking");
  assert.deepEqual(page.peer.remote.at(-1), { type: "answer", sdp: "their answer" });
  const ack = page.sent("ACK");
  assert.deepEqual(
    [ack.uri, header(ack, "CSeq"), tagOf(header(ack, "To") ?? "")],
    ["sip:engine@rusterisk.invalid", "1 ACK", "engine"],
  );
  // The engine says its answer again until it has heard that.
  await page.answers("INVITE", 200, [["Contact", ENGINE]], "their answer");
  assert.equal(page.howMany("ACK"), 2);
  assert.equal(header(page.sent("ACK"), "CSeq"), "1 ACK");

  page.phone.hangUp(id);
  const bye = page.sent("BYE");
  assert.deepEqual(
    [bye.uri, header(bye, "CSeq"), tagOf(header(bye, "To") ?? "")],
    ["sip:engine@rusterisk.invalid", "2 BYE", "engine"],
  );
  assert.deepEqual(stateOf(page, id), ["ended", "hung_up"]);
  assert.equal(page.peer.isClosed, true);
  assert.equal(page.peer.tracks[0]?.readyState, "ended");
  await page.answers("BYE", 200);
  // The page can say for a while why it is over.
  await page.passes(3_999);
  assert.equal(page.phone.state.calls.length, 1);
  await page.passes(1);
  assert.deepEqual(page.phone.state.calls, []);
});

test("a number for help in an emergency is never sent", async () => {
  const page = await Page.ready();
  for (const number of ["000", "0 0 0", "+61 000", "112#", "911"]) {
    assert.deepEqual(page.phone.call(number), { type: "emergency" });
  }
  await settled();
  assert.equal(page.howMany("INVITE"), 0);
  assert.deepEqual(page.phone.state.calls, []);
  // The page hears that also from a phone that is not connected.
  assert.deepEqual(new Page().phone.call("000"), { type: "emergency" });
});

test("what cannot be dialled, or not now, is said at once", async () => {
  assert.throws(() => new Page().phone.call("102"), /not connected/);
  const page = await Page.ready();
  assert.throws(() => page.phone.call("anna"), /not a number/);
  for (const number of ["1", "2", "3", "4"]) made(page, number);
  assert.throws(() => page.phone.call("5"), /too many/);
});

test("a call that is given up before the engine has said anything is taken back with its first word", async () => {
  const page = await Page.ready();
  const id = made(page, "102");
  await settled();
  page.phone.hangUp(id);
  assert.deepEqual(stateOf(page, id), ["ended", "hung_up"]);
  assert.equal(page.howMany("CANCEL"), 0);
  await page.answers("INVITE", 100);
  const [sent, taken] = [page.sent("INVITE"), page.sent("CANCEL")];
  assert.deepEqual(
    [branchOf(taken), taken.uri, header(taken, "To"), header(taken, "CSeq")],
    [branchOf(sent), sent.uri, header(sent, "To"), "1 CANCEL"],
  );
  await page.answers("INVITE", 180);
  assert.equal(page.howMany("CANCEL"), 1);
  await page.answers("CANCEL", 200);
  await page.answers("INVITE", 487);
  const ack = page.sent("ACK");
  assert.deepEqual([branchOf(ack), header(ack, "CSeq")], [branchOf(sent), "1 ACK"]);
  assert.equal(tagOf(header(ack, "To") ?? ""), "engine");
  assert.deepEqual(stateOf(page, id), ["ended", "hung_up"]);
  assert.equal(page.howMany("BYE"), 0);
});

test("a call that is given up before it was sent is never sent", async () => {
  const page = await Page.ready();
  const id = made(page, "102");
  page.phone.hangUp(id);
  await settled();
  assert.deepEqual(stateOf(page, id), ["ended", "hung_up"]);
  assert.equal(page.howMany("INVITE"), 0);
});

test("a call that is answered in the moment in which it is given up is ended", async () => {
  const page = await Page.ready();
  const id = made(page, "102");
  await settled();
  await page.answers("INVITE", 180);
  page.phone.hangUp(id);
  assert.equal(page.howMany("CANCEL"), 1);
  await page.answers("INVITE", 200, [["Contact", ENGINE]], "their answer");
  assert.equal(header(page.sent("ACK"), "CSeq"), "1 ACK");
  assert.equal(header(page.sent("BYE"), "CSeq"), "2 BYE");
  assert.deepEqual(stateOf(page, id), ["ended", "hung_up"]);
});

test("a call that is given up while the browser takes the answer in is ended at the engine", async () => {
  const page = await Page.ready();
  const id = made(page, "102");
  await settled();
  page.peer.takesLong = true;
  await page.answers("INVITE", 200, [["Contact", ENGINE]], "their answer");
  assert.equal(page.shows(id).state, "talking");
  page.phone.hangUp(id);
  assert.equal(header(page.sent("BYE"), "CSeq"), "2 BYE");
  page.peer.goesOn();
  await settled();
  assert.deepEqual(stateOf(page, id), ["ended", "hung_up"]);
  assert.deepEqual([page.howMany("BYE"), page.howMany("CANCEL")], [1, 0]);
});

test("an answer that the browser cannot make sound of ends the call", async () => {
  const page = await Page.ready();
  const id = made(page, "102");
  await settled();
  await page.answers("INVITE", 200, [["Contact", ENGINE]], "nonsense");
  assert.deepEqual(stateOf(page, id), ["ended", "failed"]);
  assert.equal(header(page.sent("BYE"), "CSeq"), "2 BYE");
});

test("a call that is refused says why", async () => {
  const page = await Page.ready();
  const limit: [string, string] = ["X-Rusterisk-Why", "limit"];
  const closed: [string, string] = ["X-Rusterisk-Why", "not_open"];
  const all: [number, [string, string][], string][] = [
    [486, [], "busy"],
    [600, [], "busy"],
    [480, [], "no_answer"],
    [408, [], "no_answer"],
    [404, [], "not_found"],
    [484, [], "not_found"],
    [603, [], "refused"],
    [403, [], "refused"],
    [403, [limit], "limit"],
    [403, [closed], "not_open"],
    [503, [], "failed"],
  ];
  for (const [code, more, why] of all) {
    const id = made(page, "102");
    await settled();
    await page.answers("INVITE", code, more);
    assert.deepEqual(stateOf(page, id), ["ended", why], `${code}`);
    assert.equal(branchOf(page.sent("ACK")), branchOf(page.sent("INVITE")));
    assert.equal(page.peer.isClosed, true);
  }
  assert.equal(page.howMany("ACK"), all.length);
});

// --- Calls in ---

test("a call in rings, is answered, and is ended by the caller", async () => {
  const page = await Page.ready({ ringtone: "/ring.mp3" });
  const id = await page.isCalled();
  const ringing = page.replied(180);
  assert.match(header(ringing, "To") ?? "", /;tag=\w+$/);
  assert.match(header(ringing, "Contact") ?? "", /;transport=ws>$/);
  const { direction, state, number, name, record } = page.shows(id);
  assert.deepEqual(
    [direction, state, number, name, record],
    ["in", "ringing", "102", "Ben", "record of c1"],
  );
  const [ringer] = page.players;
  assert.deepEqual([ringer?.src, ringer?.loop], ["/ring.mp3", true]);
  await settled();
  assert.equal(ringer?.isPlaying, true);
  // The same call a second time is no second call.
  page.socket.says(invite("c1", BEN));
  await settled();
  assert.equal(page.phone.state.calls.length, 1);

  page.phone.answer(id);
  await settled();
  const ok = page.replied(200);
  assert.deepEqual(
    [ok.body, header(ok, "Content-Type"), header(ok, "To"), header(ok, "CSeq")],
    ["answer to: their offer", "application/sdp", header(ringing, "To"), "1 INVITE"],
  );
  assert.equal(page.shows(id).state, "talking");
  assert.equal(ringer?.isPlaying, false);
  await page.asks("ACK", ok);
  page.peer.hears();
  await settled();
  const player = page.players.at(-1);
  assert.deepEqual([player?.srcObject, player?.isPlaying], ["their sound", true]);

  await page.asks("BYE", ok);
  assert.equal(header(page.replied(200), "CSeq"), "7 BYE");
  assert.deepEqual(stateOf(page, id), ["ended", "ended"]);
  assert.equal(player?.srcObject, null);
});

test("a caller who hides their number has none", async () => {
  const page = await Page.ready();
  const id = await page.isCalled("c1", HIDDEN);
  assert.deepEqual([page.shows(id).number, page.shows(id).name], ["", null]);
});

test("a caller who wants our offer gets it, and answers it later", async () => {
  const page = await Page.ready();
  const id = await page.isCalled("c1", BEN, "");
  page.phone.answer(id);
  await settled();
  const ok = page.replied(200);
  assert.equal(ok.body, "offer 1, sendrecv");
  await page.asks("ACK", ok, [], "their late answer");
  assert.deepEqual(page.peer.remote, [{ type: "answer", sdp: "their late answer" }]);
});

test("a caller who gives up is missed, and a call that another phone takes is elsewhere", async () => {
  const page = await Page.ready();
  const missed = await page.isCalled("c1");
  page.socket.says(cancel("c1", BEN));
  await settled();
  assert.equal(header(page.replied(200), "CSeq"), "1 CANCEL");
  assert.equal(header(page.replied(487), "CSeq"), "1 INVITE");
  assert.match(header(page.replied(487), "To") ?? "", /;tag=\w+$/);
  assert.deepEqual(stateOf(page, missed), ["ended", "missed"]);
  const taken = await page.isCalled("c2");
  page.socket.says(cancel("c2", BEN, [OTHER_PHONE]));
  await settled();
  assert.deepEqual(stateOf(page, taken), ["ended", "elsewhere"]);
  // Nothing can be taken back that is not there.
  page.socket.says(cancel("c9", BEN));
  await settled();
  assert.equal(header(page.replied(481), "Call-ID"), "c9");
});

test("a call that the person does not want is busy, and so is a fifth one", async () => {
  const page = await Page.ready();
  const id = await page.isCalled("c1");
  page.phone.hangUp(id);
  assert.equal(header(page.replied(486), "Call-ID"), "c1");
  assert.deepEqual(stateOf(page, id), ["ended", "hung_up"]);
  for (const call of ["c2", "c3", "c4", "c5"]) await page.isCalled(call);
  page.socket.says(invite("c6", BEN));
  await settled();
  assert.equal(header(page.replied(486), "Call-ID"), "c6");
  assert.equal(page.phone.state.calls.length, 5);
});

test("a call that waits for an answer ends with the connection, and one that is up stays", async () => {
  const page = await Page.ready();
  const up = await page.talksTo("102");
  const rings = await page.isCalled("c1");
  const out = made(page, "103");
  await settled();
  page.socket.drops();
  assert.deepEqual(stateOf(page, rings), ["ended", "failed"]);
  assert.deepEqual(stateOf(page, out), ["ended", "failed"]);
  // It waits since the other number was dialled, and it is still there.
  assert.equal(page.shows(up).state, "held");
});

// --- Inside a call ---

test("a call is held and taken back, and stays muted through it", async () => {
  const page = await Page.ready();
  const id = await page.talksTo("102");
  const [track] = page.peer.tracks;
  page.phone.mute(id, true);
  assert.deepEqual([track?.enabled, page.shows(id).muted], [false, true]);
  page.phone.mute(id, false);
  assert.equal(track?.enabled, true);

  const holding = page.phone.hold(id, true);
  await settled();
  const sent = page.sent("INVITE");
  assert.deepEqual([sent.body, header(sent, "CSeq")], ["offer 2, sendonly", "2 INVITE"]);
  await page.answers("INVITE", 200, [], "their answer to the hold");
  await holding;
  assert.equal(header(page.sent("ACK"), "CSeq"), "2 ACK");
  assert.deepEqual([page.shows(id).state, track?.enabled], ["held", false]);
  // Nothing of the room goes out while it waits, whatever the person does about the microphone.
  page.phone.mute(id, true);
  page.phone.mute(id, false);
  assert.equal(track?.enabled, false);
  assert.deepEqual(page.peer.remote.at(-1), { type: "answer", sdp: "their answer to the hold" });

  page.phone.mute(id, true);
  const back = page.phone.hold(id, false);
  await settled();
  assert.equal(page.sent("INVITE").body, "offer 3, sendrecv");
  await page.answers("INVITE", 200, [], "their answer");
  await back;
  assert.deepEqual([page.shows(id).state, track?.enabled], ["talking", false]);
  page.phone.mute(id, false);
  assert.equal(track?.enabled, true);
});

test("one microphone, one conversation: whatever else is up waits when a call is answered or begun", async () => {
  const page = await Page.ready();
  const first = await page.isCalled("c1");
  page.phone.answer(first);
  await settled();
  const [one] = page.peer.tracks;
  page.peer.hears();
  const heard = page.players.at(-1);
  assert.deepEqual([page.shows(first).state, one?.enabled, heard?.muted], ["talking", true, false]);

  // A second caller is answered. From that moment the first one hears nothing of the room and is
  // not heard, before the phone system has said anything to the hold.
  const second = await page.isCalled("c2");
  assert.equal(one?.enabled, true);
  page.phone.answer(second);
  assert.deepEqual([page.shows(first).state, one?.enabled, heard?.muted], ["held", false, true]);
  await settled();
  const [two] = page.peer.tracks;
  assert.deepEqual([page.shows(second).state, two?.enabled], ["talking", true]);
  assert.equal(page.change("c1").body, "offer 1, sendonly");
  await page.agrees("c1");
  assert.deepEqual([page.shows(first).state, one?.enabled], ["held", false]);

  // A number is dialled: the one who talks now waits as well, and the microphone goes nowhere
  // until somebody has answered.
  const third = made(page, "103");
  assert.deepEqual([page.shows(second).state, two?.enabled], ["held", false]);
  await settled();
  const [three] = page.peer.tracks;
  assert.equal(three?.enabled, false);
  await page.agrees("c2");
  await page.answers("INVITE", 200, [["Contact", ENGINE]], "their answer");
  assert.deepEqual([page.shows(third).state, three?.enabled], ["talking", true]);
  assert.deepEqual([one?.enabled, two?.enabled], [false, false]);

  // Whoever is taken back gets the microphone, and the one who had it waits.
  const back = page.phone.hold(first, false);
  await settled();
  assert.equal(page.change("c1").body, "offer 2, sendrecv");
  assert.equal(three?.enabled, true);
  await page.agrees("c1", 200, "their answer");
  await back;
  const states = [first, second, third].map((id) => page.shows(id).state);
  assert.deepEqual(states, ["talking", "held", "held"]);
  assert.deepEqual([one?.enabled, two?.enabled, three?.enabled], [true, false, false]);
  assert.equal(heard?.muted, false);
  // Never two at once, whatever the person does about the microphone of one that waits.
  page.phone.mute(second, true);
  page.phone.mute(second, false);
  assert.equal(two?.enabled, false);
});

test("a call waits for another one even if the phone system refuses the hold", async () => {
  const page = await Page.ready();
  const first = await page.talksTo("102");
  const [one] = page.peer.tracks;
  page.peer.hears();
  const heard = page.players.at(-1);
  const second = await page.isCalled("c2");
  page.phone.answer(second);
  await settled();
  const asked = page.sent("INVITE");
  assert.equal(asked.body, "offer 2, sendonly");
  page.socket.says(replyTo(asked, 488, "It says so", "engine"));
  await settled();
  // Only the music is missing. Nothing of the second call goes to the first, and it is not heard.
  assert.deepEqual([page.shows(first).state, one?.enabled, heard?.muted], ["held", false, true]);
  assert.equal(page.shows(second).state, "talking");
  // The next offer says what is true, and the call can be taken back.
  const back = page.phone.hold(first, false);
  await settled();
  assert.equal(page.sent("INVITE").body, "offer 3, sendrecv");
  await page.answers("INVITE", 200, [], "their answer");
  await back;
  assert.deepEqual([page.shows(first).state, one?.enabled, heard?.muted], ["talking", true, false]);
  assert.equal(page.shows(second).state, "held");
});

test("a call that is answered while the person talks in another one again waits", async () => {
  const page = await Page.ready();
  const first = await page.talksTo("102");
  const firstCall = header(page.sent("INVITE"), "Call-ID") ?? "";
  const [one] = page.peer.tracks;
  const second = made(page, "103");
  await settled();
  const [two] = page.peer.tracks;
  const dialled = page.sent("INVITE");
  await page.agrees(firstCall);
  // It still rings there, and the person goes back to say so.
  const back = page.phone.hold(first, false);
  await settled();
  await page.agrees(firstCall, 200, "their answer");
  await back;
  assert.deepEqual([page.shows(first).state, one?.enabled, two?.enabled], ["talking", true, false]);
  // Now the other one answers. The person chose the first call last, so this one hears the music.
  page.socket.says(replyTo(dialled, 200, "It says so", "engine", [["Contact", ENGINE]], "answer"));
  await settled();
  assert.deepEqual([page.shows(second).state, two?.enabled, one?.enabled], ["held", false, true]);
  assert.equal(page.sent("INVITE").body, "offer 2, sendonly");
});

test("a hold that the engine refuses leaves the call as it was", async () => {
  const page = await Page.ready();
  const id = await page.talksTo("102");
  const holding = page.phone.hold(id, true);
  await settled();
  const sent = page.sent("INVITE");
  const refused = assert.rejects(holding, /488/);
  await page.answers("INVITE", 488);
  await refused;
  const ack = page.sent("ACK");
  assert.deepEqual([branchOf(ack), header(ack, "CSeq")], [branchOf(sent), "2 ACK"]);
  assert.deepEqual(
    [page.peer.sound.direction, page.peer.signalingState, page.shows(id).state],
    ["sendrecv", "stable", "talking"],
  );
});

test("the keys of the keypad go into the sound", async () => {
  const page = await Page.ready();
  const id = await page.talksTo("102");
  page.phone.keypad(id, "12#");
  assert.deepEqual(page.peer.keys, ["12#"]);
  assert.throws(() => page.phone.keypad(id, "1x"), /not keys/);
  assert.throws(() => page.phone.keypad("nothing", "1"), /no such call/);
  // The page hears when they did not go, so that it does not show them as sent.
  page.peer.takesNoKeys = true;
  assert.throws(() => page.phone.keypad(id, "3"), /cannot send keys/);
  const ringing = await page.isCalled();
  assert.throws(() => page.phone.keypad(ringing, "4"), /cannot send keys/);
  assert.deepEqual(page.peer.keys, ["12#"]);
});

test("the engine changes the sound of a call, with its offer or with ours", async () => {
  const page = await Page.ready();
  const id = await page.isCalled();
  page.phone.answer(id);
  await settled();
  const ok = page.replied(200);
  await page.asks("INVITE", ok, [], "their second offer");
  const second = page.replied(200);
  assert.deepEqual(
    [header(second, "CSeq"), second.body, header(second, "To")],
    ["7 INVITE", "answer to: their second offer", header(ok, "To")],
  );
  await page.asks("INVITE", ok);
  assert.equal(page.replied(200).body, "offer 1, sendrecv");
  await page.asks("ACK", ok, [], "their late answer");
  assert.deepEqual(page.peer.remote.at(-1), { type: "answer", sdp: "their late answer" });
  await page.asks("INVITE", ok, [], "nonsense");
  assert.equal(header(page.replied(488), "CSeq"), "7 INVITE");
  assert.equal(page.shows(id).state, "talking");
  // An offer that the browser has taken in and cannot answer is put aside, so that the next goes.
  page.peer.cannotAnswer = true;
  await page.asks("INVITE", ok, [], "their third offer");
  const refusals = page.socket.sent.filter((message) => message.code === 488);
  assert.deepEqual([refusals.length, page.peer.signalingState], [2, "stable"]);
  page.peer.cannotAnswer = false;
  await page.asks("INVITE", ok, [], "their fourth offer");
  assert.equal(page.replied(200).body, "answer to: their fourth offer");
});

test("a call is given to a number, and the engine ends it", async () => {
  const page = await Page.ready();
  const id = await page.talksTo("0412345678");
  const giving = page.phone.transfer(id, "1 02");
  await settled();
  assert.equal(header(page.sent("REFER"), "Refer-To"), "<sip:102@rusterisk.invalid>");
  await page.answers("REFER", 202);
  await giving;
  await page.asks("NOTIFY", page.sent("ACK"), [["Event", "refer"]], "SIP/2.0 200 OK");
  assert.equal(header(page.replied(200), "CSeq"), "7 NOTIFY");
  await page.asks("BYE", page.sent("ACK"));
  assert.deepEqual(stateOf(page, id), ["ended", "transferred"]);
  await assert.rejects(page.phone.transfer(id, "102"), /no such call/);
});

test("a call that could not be given away stays, and ends like any other", async () => {
  const page = await Page.ready();
  const id = await page.talksTo("0412345678");
  await assert.rejects(page.phone.transfer(id, "000"), /emergency/);
  await assert.rejects(page.phone.transfer(id, "anna"), /not a number/);
  assert.equal(page.howMany("REFER"), 0);
  const refused = assert.rejects(page.phone.transfer(id, "102"), /403/);
  await settled();
  await page.answers("REFER", 403);
  await refused;
  const giving = page.phone.transfer(id, "102");
  await settled();
  await page.answers("REFER", 202);
  await giving;
  await page.asks("NOTIFY", page.sent("ACK"), [["Event", "refer"]], "SIP/2.0 486 Busy Here");
  assert.equal(page.shows(id).state, "talking");
  await page.asks("BYE", page.sent("ACK"));
  assert.deepEqual(stateOf(page, id), ["ended", "ended"]);
});

test("two calls are joined, and the one whose number is known is the one who stays", async () => {
  for (const [caller, turned] of [
    [BEN, false],
    [HIDDEN, true],
  ] as const) {
    const page = await Page.ready();
    const first = await page.isCalled("c1", caller);
    page.phone.answer(first);
    await settled();
    const second = await page.talksTo("103");
    // Whoever is to be given away does not hear what is asked about them.
    await page.agrees("c1");
    assert.deepEqual([page.shows(first).state, page.shows(second).state], ["held", "talking"]);
    const [one, other] = turned ? [second, first] : [first, second];
    const joining = page.phone.transferTo(one, other);
    await settled();
    const [refer, sent] = [page.sent("REFER"), page.sent("INVITE")];
    const ours = tagOf(header(sent, "From") ?? "");
    const names = `${header(sent, "Call-ID")};to-tag=engine;from-tag=${ours}`;
    assert.equal(header(refer, "Call-ID"), "c1");
    assert.equal(
      header(refer, "Refer-To"),
      `<sip:103@rusterisk.invalid?Replaces=${encodeURIComponent(names)}>`,
    );
    await page.answers("REFER", 202);
    await joining;
    await assert.rejects(page.phone.transferTo(first, first), /same call/);
  }
  const page = await Page.ready();
  const first = await page.isCalled("c1", HIDDEN);
  const second = await page.isCalled("c2", HIDDEN);
  await assert.rejects(page.phone.transferTo(first, second), /hide/);
});

test("two calls that could not be joined both end like any other", async () => {
  const page = await Page.ready();
  const first = await page.isCalled("c1", BEN);
  page.phone.answer(first);
  await settled();
  const ok = page.replied(200);
  const second = await page.talksTo("103");
  const call = header(page.sent("INVITE"), "Call-ID");
  await page.agrees("c1");
  const joining = page.phone.transferTo(first, second);
  await settled();
  await page.answers("REFER", 202);
  await joining;
  await page.asks("NOTIFY", ok, [["Event", "refer"]], "SIP/2.0 486 Busy Here");
  // Both are still there, and then the one who was called hangs up.
  const theirs = page.socket.sent.filter(
    (message) => message.method === "ACK" && header(message, "Call-ID") === call,
  );
  await page.asks("BYE", theirs.at(-1) ?? ok);
  assert.deepEqual(stateOf(page, second), ["ended", "ended"]);
  await page.asks("BYE", ok);
  assert.deepEqual(stateOf(page, first), ["ended", "ended"]);
});

// --- Sound ---

test("a call that never gets any sound is ended, and the phone stops ringing for the network's sake", async () => {
  // The engine did not answer the sound check, so the first call is the one that shows it.
  const page = new Page();
  const starting = page.phone.start();
  await page.opens();
  await page.answers("INVITE", 404);
  await page.answers("REGISTER", 200);
  await starting;
  const id = await page.talksTo("102");
  await page.passes(9_999);
  assert.equal(page.shows(id).state, "talking");
  await page.passes(1);
  assert.deepEqual(stateOf(page, id), ["ended", "no_sound"]);
  assert.equal(page.status, "network_blocked");
  assert.equal(page.howMany("BYE"), 1);
  assert.equal(header(page.sent("REGISTER"), "Expires"), "0");
});

test("before it says that it is here, a page finds out whether sound gets through", async () => {
  const page = new Page();
  const starting = page.phone.start();
  await page.opens();
  const check = page.sent("INVITE");
  assert.equal(check.uri, "sip:*99@rusterisk.invalid");
  assert.equal(page.howMany("REGISTER"), 0);
  await page.answers("INVITE", 100);
  await page.answers("INVITE", 200, [["Contact", ENGINE]], "the tone");
  assert.equal(header(page.sent("ACK"), "Call-ID"), header(check, "Call-ID"));
  // Nobody hears the tone, and it is no call of the person.
  page.peer.hears();
  assert.deepEqual([page.players.length, page.phone.state.calls], [0, []]);
  assert.deepEqual(
    [page.howMany("BYE"), page.howMany("REGISTER"), page.status],
    [0, 0, "connecting"],
  );
  // As soon as there is sound, it hangs up and signs in.
  page.peer.becomes("connected");
  await settled();
  assert.equal(header(page.sent("BYE"), "Call-ID"), header(check, "Call-ID"));
  assert.deepEqual([page.peer.isClosed, page.howMany("REGISTER")], [true, 1]);
  await page.answers("BYE", 200);
  await page.answers("REGISTER", 200);
  await starting;
  assert.equal(page.status, "ready");
  assert.deepEqual(page.phone.state.calls, []);

  // On this network it knows now. Once the browser says that the network is back, it does not.
  for (const [isAnother, checks] of [
    [false, 0],
    [true, 1],
  ] as const) {
    page.socket.drops();
    if (isAnother) page.isOnline();
    await page.passes(1_000);
    await page.opens();
    assert.equal(page.howMany("INVITE"), checks);
    if (isAnother) await page.hasSound();
    await page.answers("REGISTER", 200);
    assert.equal(page.status, "ready");
  }
});

test("a network that lets no sound through is known before anybody calls", async () => {
  for (const fails of [false, true]) {
    const page = new Page();
    const starting = page.phone.start();
    await page.opens();
    await page.answers("INVITE", 200, [["Contact", ENGINE]], "the tone");
    if (fails) {
      page.peer.becomes("failed");
    } else {
      await page.passes(9_999);
      assert.deepEqual([page.status, page.howMany("BYE")], ["connecting", 0]);
      await page.passes(1);
    }
    await starting;
    // It has never said that it is here, so no call comes to it, and its other phones ring.
    assert.deepEqual([page.status, page.howMany("BYE")], ["network_blocked", 1]);
    assert.deepEqual([page.howMany("REGISTER"), page.phone.state.calls], [0, []]);
    await page.answers("BYE", 200);
    assert.equal(page.socket.closedWith, 4000);

    // The person tries again, and then it is asked again.
    const again = page.phone.start();
    await page.connects();
    await again;
    assert.deepEqual([page.status, page.sockets.length, page.checks.length], ["ready", 2, 3]);
  }
});

test("an engine that does not answer the sound check is asked to take the page all the same", async () => {
  for (const says of [404, 486, 503]) {
    const page = new Page();
    const starting = page.phone.start();
    await page.opens();
    await page.answers("INVITE", says);
    assert.equal(page.howMany("ACK"), 1);
    await page.answers("REGISTER", 200);
    await starting;
    assert.deepEqual([page.status, page.phone.state.calls], ["ready", []]);
    // It does not know its network yet, so the next connection asks again.
    page.socket.drops();
    await page.passes(1_000);
    await page.opens();
    assert.equal(page.howMany("INVITE"), 1);
  }
});

test("a page that is stopped while it checks its sound does not say that it is here", async () => {
  const page = new Page();
  void page.phone.start();
  await page.opens();
  page.phone.stop();
  assert.equal(page.status, "away");
  await page.answers("INVITE", 200, [["Contact", ENGINE]], "the tone");
  await page.passes(10_000);
  assert.equal(page.status, "away");
  for (const register of page.socket.sent.filter(({ method }) => method === "REGISTER")) {
    assert.equal(header(register, "Expires"), "0");
  }
});

test("a page that is away does not check its sound", async () => {
  const page = new Page();
  const starting = page.phone.start();
  await page.opens();
  await page.answers("INVITE", 404);
  await page.answers("REGISTER", 200);
  await starting;
  // It has a call, so it comes back, and nobody is to ring it.
  await page.talksTo("102");
  page.phone.stop();
  page.socket.drops();
  await page.passes(1_000);
  await page.opens();
  assert.equal(page.howMany("INVITE"), 0);
  assert.equal(header(page.sent("REGISTER"), "Expires"), "0");
});

test("where sound has got through, a call without sound ends alone", async () => {
  // The sound check has passed.
  const page = await Page.ready();
  const id = await page.talksTo("102");
  await page.passes(10_000);
  assert.deepEqual(stateOf(page, id), ["ended", "no_sound"]);
  assert.deepEqual([page.status, page.howMany("REGISTER")], ["ready", 1]);

  // The same when the browser has said that the network is back, and a call that has its sound
  // is still up: that call is the proof.
  const first = await page.isCalled("c1");
  page.phone.answer(first);
  await settled();
  page.peer.becomes("connected");
  page.isOnline();
  const second = await page.isCalled("c2");
  page.phone.answer(second);
  await settled();
  await page.passes(10_000);
  assert.deepEqual(stateOf(page, second), ["ended", "no_sound"]);
  assert.deepEqual([page.shows(first).state, page.status], ["held", "ready"]);
  assert.equal(page.howMany("REGISTER"), 1);
});

test("a hang-up that could not be said is said on the next connection", async () => {
  const page = await Page.ready();
  const id = await page.talksTo("102");
  page.peer.becomes("connected");
  const call = header(page.sent("INVITE"), "Call-ID");
  page.socket.drops();
  page.phone.hangUp(id);
  assert.deepEqual(stateOf(page, id), ["ended", "hung_up"]);
  await page.passes(1_000);
  await page.opens();
  assert.equal(page.howMany("BYE"), 0);
  await page.answers("REGISTER", 200);
  const bye = page.sent("BYE");
  assert.equal(header(bye, "Call-ID"), call);
  assert.equal(tagOf(header(bye, "To") ?? ""), "engine");
  // If the engine has ended the call by itself meanwhile, that is as good.
  await page.answers("BYE", 481);
  assert.equal(page.status, "ready");
  // It is said once.
  page.socket.drops();
  await page.passes(2_000);
  await page.connects();
  assert.equal(page.howMany("BYE"), 0);
});

test("a page that is away comes back once to say that its call is over", async () => {
  const away = async () => {
    const page = await Page.ready();
    const id = await page.talksTo("102");
    page.phone.stop();
    await page.answers("REGISTER", 200);
    page.socket.drops();
    page.phone.hangUp(id);
    return page;
  };
  const page = await away();
  await page.passes(1_000);
  await page.opens();
  assert.equal(header(page.sent("REGISTER"), "Expires"), "0");
  await page.answers("REGISTER", 200);
  await page.answers("BYE", 200);
  assert.deepEqual([page.socket.closedWith, page.status], [4000, "away"]);
  await page.passes(120_000);
  assert.deepEqual([page.sockets.length, page.tickets], [2, 2]);

  // Without a way for a minute, the engine has ended the call by itself, and the page stops
  // trying.
  const other = await away();
  other.server = async () => Promise.reject(new Error("The other system is away."));
  await other.passes(59_999);
  assert.equal(other.tickets, 6);
  await other.passes(180_000);
  assert.deepEqual([other.tickets, other.sockets.length, other.status], [6, 1, "away"]);
});

test("a call that loses its sound for good is ended, and the phone stays", async () => {
  const page = await Page.ready();
  const id = await page.talksTo("102");
  page.peer.becomes("connected");
  await page.passes(10_000);
  assert.equal(page.shows(id).state, "talking");
  page.peer.becomes("failed");
  assert.deepEqual(stateOf(page, id), ["ended", "no_sound"]);
  assert.equal(page.status, "ready");
});

test("sound that is gone for a while looks for a new way", async () => {
  const page = await Page.ready();
  await page.talksTo("102");
  page.peer.becomes("connected");
  page.peer.becomes("disconnected");
  page.peer.becomes("connected");
  await page.passes(3_000);
  // It came back by itself.
  assert.equal(page.howMany("INVITE"), 1);
  page.peer.becomes("disconnected");
  await page.passes(3_000);
  assert.equal(page.sent("INVITE").body, "offer 2, sendrecv, a new way");
  await page.answers("INVITE", 200, [], "their new way");
  assert.deepEqual(page.peer.remote.at(-1), { type: "answer", sdp: "their new way" });
});

test("a new way that both sides ask for at once is asked for once more", async () => {
  const page = await Page.ready();
  await page.talksTo("102");
  page.peer.becomes("connected");
  page.peer.becomes("disconnected");
  await page.passes(3_000);
  assert.equal(page.howMany("INVITE"), 2);
  await page.answers("INVITE", 491);
  // Whoever began the call waits longer than the other side, so the two do not meet again.
  await page.passes(2_999);
  assert.equal(page.howMany("INVITE"), 2);
  await page.passes(1);
  assert.equal(page.sent("INVITE").body, "offer 3, sendrecv, a new way");
  await page.answers("INVITE", 491);
  await page.passes(5_000);
  assert.equal(page.howMany("INVITE"), 3);
  // Any other refusal is taken as it is.
  const other = await Page.ready();
  await other.talksTo("102");
  other.peer.becomes("connected");
  other.peer.becomes("disconnected");
  await other.passes(3_000);
  await other.answers("INVITE", 488);
  await other.passes(5_000);
  assert.equal(other.howMany("INVITE"), 2);
});

test("a call lives through a new connection, and its sound takes a new way then", async () => {
  const page = await Page.ready();
  const id = await page.talksTo("102");
  page.peer.becomes("connected");
  page.socket.drops();
  page.peer.becomes("disconnected");
  assert.deepEqual([page.shows(id).state, page.status], ["talking", "connecting"]);
  await page.passes(1_000);
  await page.connects();
  await settled();
  const sent = page.sent("INVITE");
  assert.deepEqual(
    [sent.body, header(sent, "CSeq"), sent.uri],
    ["offer 2, sendrecv, a new way", "2 INVITE", "sip:engine@rusterisk.invalid"],
  );
  await page.answers("INVITE", 200, [], "their new way");
  assert.equal(header(page.sent("ACK"), "CSeq"), "2 ACK");
  assert.deepEqual([page.shows(id).state, page.status], ["talking", "ready"]);
});

test("the page hears when the browser wants a click before it plays anything", async () => {
  const page = await Page.ready();
  page.playsAtOnce = false;
  await page.talksTo("102");
  page.peer.hears();
  await settled();
  assert.equal(page.phone.state.needs_click, true);
  const player = page.players.at(-1);
  assert.ok(player);
  player.isAllowed = true;
  // The page calls this in a click.
  await page.phone.start();
  await settled();
  assert.deepEqual([page.phone.state.needs_click, player.isPlaying], [false, true]);
  assert.equal(page.howMany("REGISTER"), 1);
});

test("the person chooses the headset for talking and another speaker for ringing", async () => {
  const page = await Page.ready({ ringtone: "/ring.mp3" });
  assert.deepEqual(await page.phone.devices(), {
    microphones: [{ id: "m1", label: "Headset" }],
    speakers: [
      { id: "s1", label: "Headset" },
      { id: "s2", label: "Speakers" },
    ],
  });
  await page.talksTo("102");
  page.peer.hears();
  await settled();
  const [before] = page.peer.tracks;
  await page.phone.use({ speaker: "s1", ringer: "s2", microphone: "m1" });
  assert.equal(before?.readyState, "ended");
  assert.equal(page.players.at(-1)?.sink, "s1");
  const [old, next] = page.microphones;
  assert.deepEqual([next?.id, old?.track.readyState], ["m1", "ended"]);
  // The call that is up talks through the new one.
  assert.equal(page.peer.tracks[0], next?.track.copies[0]);
  await page.isCalled();
  await settled();
  assert.equal(page.players.at(-1)?.sink, "s2");
});

test("a mute that comes while the microphone is changed holds for the new one", async () => {
  const page = await Page.ready();
  const id = await page.talksTo("102");
  page.peer.whileReplacing = () => page.phone.mute(id, true);
  await page.phone.use({ microphone: "m1" });
  const next = page.microphones.at(-1)?.track.copies[0];
  assert.equal(page.peer.tracks[0], next);
  assert.deepEqual([next?.enabled, page.shows(id).muted], [false, true]);
  page.phone.mute(id, false);
  assert.equal(next?.enabled, true);
});

test("a call that ends while the microphone is changed leaves nothing open", async () => {
  const page = await Page.ready();
  const gone = await page.talksTo("102");
  const [ending] = page.peers;
  const stays = await page.isCalled("c1");
  page.phone.answer(stays);
  await settled();
  assert.ok(ending);
  ending.whileReplacing = () => page.phone.hangUp(gone);
  await page.phone.use({ microphone: "m1" });
  const [old, next] = page.microphones;
  const [unused, used] = next?.track.copies ?? [];
  // The copy for the call that is over is stopped, and the other call talks through the new one.
  assert.deepEqual([old?.track.readyState, unused?.readyState], ["ended", "ended"]);
  assert.deepEqual([page.peer.tracks[0], used?.readyState, used?.enabled], [used, "live", true]);
});

test("the microphone is given back when nobody can be rung here and no call is up", async () => {
  const page = await Page.ready();
  const [first] = page.microphones;
  const id = await page.talksTo("102");
  page.phone.stop();
  // A call that is up keeps it.
  assert.equal(first?.track.readyState, "live");
  page.phone.hangUp(id);
  assert.equal(first?.track.readyState, "ended");
  void page.phone.start();
  await settled();
  assert.deepEqual([page.microphones.length, page.microphones[1]?.track.readyState], [2, "live"]);

  // The same when a newer page of the person has taken over.
  const older = await Page.ready();
  older.socket.drops(4001);
  assert.deepEqual([older.status, older.microphones[0]?.track.readyState], ["elsewhere", "ended"]);
});

test("a call that is up is heard again through the microphone that is chosen next", async () => {
  const page = await Page.ready();
  await page.talksTo("102");
  page.microphones[0]?.track.ends();
  await settled();
  assert.equal(page.peer.tracks[0]?.readyState, "ended");
  await page.phone.use({ microphone: "m1" });
  const next = page.microphones.at(-1)?.track.copies[0];
  assert.equal(page.microphones.length, 2);
  assert.deepEqual([page.peer.tracks[0], next?.readyState, next?.enabled], [next, "live", true]);
});

test("two clicks after the microphone has gone leave the call with one copy that is heard", async () => {
  const page = await Page.ready();
  await page.talksTo("102");
  page.microphones[0]?.track.ends();
  await settled();
  assert.equal(page.status, "no_microphone");
  void page.phone.start();
  void page.phone.start();
  await settled();
  const carried = page.peer.tracks[0];
  const copies = page.microphones.at(-1)?.track.copies ?? [];
  assert.equal(page.microphones.length, 2);
  assert.deepEqual([carried?.readyState, carried?.enabled], ["live", true]);
  // Nothing else of it stays open.
  assert.deepEqual(
    copies.filter((copy) => copy.readyState === "live"),
    [carried],
  );
});

test("of two microphones that are chosen one after the other, the second is the one", async () => {
  const page = await Page.ready();
  await page.talksTo("102");
  const first = page.phone.use({ microphone: "m1" });
  const second = page.phone.use({ microphone: "m2" });
  await Promise.all([first, second]);
  const [, one, two] = page.microphones;
  assert.deepEqual([one?.id, two?.id], ["m1", "m2"]);
  assert.deepEqual([one?.track.readyState, two?.track.readyState], ["ended", "live"]);
  assert.equal(page.peer.tracks[0], two?.track.copies[0]);
});

test("a microphone that is not there is not asked for again and again", async () => {
  const page = await Page.ready();
  page.missing = "m9";
  const id = await page.talksTo("102");
  await assert.rejects(page.phone.use({ microphone: "m9" }), /no such microphone/);
  // The call goes on with the one that it has, and the next start does not ask for the other one.
  page.phone.hangUp(id);
  await page.answers("BYE", 200);
  page.phone.stop();
  await page.answers("REGISTER", 200);
  const starting = page.phone.start();
  await page.connects();
  await starting;
  assert.deepEqual([page.status, page.microphones.at(-1)?.id], ["ready", null]);

  // One that was chosen before the phone was started, such as the headset of yesterday.
  const next = new Page();
  next.missing = "m9";
  await next.phone.use({ microphone: "m9" });
  assert.deepEqual(next.phone.chosen, { microphone: "m9" });
  const coming = next.phone.start();
  await next.connects();
  await coming;
  assert.deepEqual([next.status, next.microphones.at(-1)?.id], ["ready", null]);
  // The page can see that it is not the one that the person chose.
  assert.deepEqual(next.phone.chosen, {});
});

test("a call that rings when the microphone goes is left to whoever can take it", async () => {
  const page = await Page.ready();
  const id = await page.isCalled("c1");
  page.microphones[0]?.track.ends();
  await settled();
  assert.deepEqual(stateOf(page, id), ["ended", "missed"]);
  assert.equal(header(page.replied(480), "Call-ID"), "c1");
});

test("a microphone that goes takes the phone out of ringing", async () => {
  const page = await Page.ready();
  page.microphones[0]?.track.ends();
  await settled();
  assert.equal(page.status, "no_microphone");
  assert.equal(header(page.sent("REGISTER"), "Expires"), "0");
  page.socket.says(invite("c1", BEN));
  await settled();
  assert.equal(header(page.replied(480), "Call-ID"), "c1");
  // What the phone has stopped itself says nothing of the kind.
  const other = await Page.ready();
  other.phone.stop();
  assert.equal(other.status, "away");
});

// --- What else the engine asks ---

test("the engine is told what the page knows, and what it does not", async () => {
  const page = await Page.ready();
  page.socket.says(alone("OPTIONS"));
  await settled();
  assert.match(header(page.replied(200), "Allow") ?? "", /^INVITE, ACK, CANCEL, BYE/);
  page.socket.says(alone("MESSAGE"));
  page.socket.says(alone("BYE", "x2"));
  page.socket.onmessage?.({ data: "no SIP at all" });
  page.socket.onmessage?.({ data: new ArrayBuffer(4) });
  await settled();
  assert.equal(header(page.replied(405), "CSeq"), "1 MESSAGE");
  assert.equal(header(page.replied(481), "Call-ID"), "x2");
  assert.equal(page.status, "ready");
});
