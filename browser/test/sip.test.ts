import assert from "node:assert/strict";
import { test } from "node:test";
import {
  addressFor,
  addressOf,
  branchOf,
  dialled,
  header,
  headers,
  isEmergency,
  isHidden,
  type Message,
  nameOf,
  parameterOf,
  parse,
  replyTo,
  sequenceOf,
  tagOf,
  userOf,
  write,
} from "../src/sip.ts";

const lines = (...all: string[]) => all.join("\r\n");

const INVITE = lines(
  "INVITE sip:page@abc.invalid;transport=ws SIP/2.0",
  "v: SIP/2.0/WSS rusterisk.invalid;branch=z9hG4bK77",
  'f: "Ben, at the desk" <sip:102@rusterisk.invalid>;tag=their',
  "t: <sip:page@rusterisk.invalid>",
  "i: c1",
  "CSeq: 1 INVITE",
  "Allow: INVITE, ACK,",
  "  BYE",
  "l: 5",
  "",
  "soundand what is too much",
);

test("a request is read, with short names and with a line that goes on", () => {
  const message = parse(INVITE);
  assert.ok(message);
  assert.equal(message.method, "INVITE");
  assert.equal(message.uri, "sip:page@abc.invalid;transport=ws");
  assert.equal(header(message, "call-id"), "c1");
  assert.equal(header(message, "Allow"), "INVITE, ACK, BYE");
  assert.equal(branchOf(message), "z9hG4bK77");
  assert.deepEqual(sequenceOf(message), { number: 1, method: "INVITE" });
  // The length that the message itself names is the end of its body.
  assert.equal(message.body, "sound");
});

test("a reply is read, with or without words behind its code", () => {
  const head = [
    "Via: SIP/2.0/WSS a.invalid;branch=z9hG4bK1",
    "From: <sip:a@b>;tag=1",
    "To: <sip:a@b>",
  ];
  const rest = [...head, "Call-ID: c", "CSeq: 2 REGISTER", "", ""];
  assert.deepEqual(
    [parse(lines("SIP/2.0 200 OK", ...rest))?.code, parse(lines("SIP/2.0 486", ...rest))?.reason],
    [200, ""],
  );
});

test("a body is counted in bytes, and without a length it is all that is left", () => {
  const message: Message = {
    method: "MESSAGE",
    uri: "sip:a@b",
    headers: [
      ["Via", "SIP/2.0/WSS a.invalid;branch=z9hG4bK1"],
      ["From", "<sip:a@b>;tag=1"],
      ["To", "<sip:a@b>"],
      ["Call-ID", "c"],
      ["CSeq", "1 MESSAGE"],
      ["Content-Length", "999"],
    ],
    body: "Grüße",
  };
  const written = write(message);
  // Its own count replaces one that is wrong.
  assert.match(written, /\r\nContent-Length: 7\r\n\r\nGrüße$/);
  assert.equal(headers(parse(written) ?? message, "l").length, 1);
  assert.equal(parse(written)?.body, "Grüße");
  assert.equal(parse(written.replace("Content-Length: 7\r\n", ""))?.body, "Grüße");
  assert.equal(parse(written.replace("Content-Length: 7", "Content-Length: 2"))?.body, "Gr");
});

test("what is no message is nothing", () => {
  const whole = INVITE;
  for (const broken of [
    "",
    "hello",
    "INVITE sip:a@b SIP/2.0\r\n",
    whole.replace("INVITE sip:page@abc.invalid;transport=ws SIP/2.0", "invite a SIP/2.0"),
    whole.replace("SIP/2.0\r\n", "SIP/3.0\r\n"),
    whole.replace("i: c1\r\n", ""),
    whole.replace("CSeq: 1 INVITE", "CSeq 1 INVITE"),
    whole.replace("INVITE sip:page@abc.invalid;transport=ws SIP/2.0", "SIP/2.0 99 Low"),
  ]) {
    assert.equal(parse(broken), null, broken);
  }
});

test("addresses, names and tags are found where they are", () => {
  const from = '"Ben, \\"B\\"" <sip:%2B61412@rusterisk.invalid;tag=inside>;tag=their;x=1';
  assert.equal(addressOf(from), "sip:%2B61412@rusterisk.invalid;tag=inside");
  assert.equal(tagOf(from), "their");
  assert.equal(parameterOf(from, "x"), "1");
  assert.equal(parameterOf(from, "y"), undefined);
  assert.equal(nameOf(from), 'Ben, "B"');
  assert.equal(userOf(addressOf(from)), "+61412");
  assert.equal(nameOf("Reception <sip:101@rusterisk.invalid>"), "Reception");
  assert.equal(nameOf("<sip:101@rusterisk.invalid>"), null);
  assert.equal(addressOf("sip:101@rusterisk.invalid;tag=1"), "sip:101@rusterisk.invalid");
  assert.equal(tagOf("sip:101@rusterisk.invalid;tag=1"), "1");
  assert.equal(userOf("sip:rusterisk.invalid"), "");
  assert.equal(userOf("tel:+61412;x=1"), "+61412");
  // A caller who hides their number.
  assert.equal(isHidden("sip:anonymous@anonymous.invalid"), true);
  assert.equal(isHidden("sip:anonymous@anonymous.invalid;transport=ws"), true);
  assert.equal(isHidden("sip:anonymous@anonymous.invalid.example"), false);
  assert.equal(userOf("sip:%ZZ@rusterisk.invalid"), "%ZZ");
});

test("a number is taken as people type it", () => {
  assert.equal(dialled(" (07) 3123-4567 "), "0731234567");
  assert.equal(dialled("+61 412 345 678"), "+61412345678");
  assert.equal(dialled("*99#"), "*99#");
  assert.equal(addressFor("*99#"), "sip:*99%23@rusterisk.invalid");
  for (const none of ["", "12+3", "anna", "101@elsewhere.example", "1;x", "1".repeat(33)]) {
    assert.equal(dialled(none), null, none);
  }
});

test("numbers for help in an emergency are known in every way of writing them", () => {
  const all = ["000", "0000", "106", "110", "111", "112", "117", "118", "119", "911", "933", "999"];
  for (const number of all) {
    for (const written of [number, `${number}#`, `+61${number}`, `+61${number}#`]) {
      assert.equal(isEmergency(dialled(written) ?? ""), true, written);
    }
  }
  assert.equal(isEmergency(dialled("0 0 0") ?? ""), true);
  for (const other of ["0001", "1120", "00", "101", "+61412000000", "0#"]) {
    assert.equal(isEmergency(other), false, other);
  }
});

test("a reply brings back what it has to, and a tag only where none is", () => {
  const request = parse(INVITE);
  assert.ok(request);
  const reply = replyTo(request, 180, "Ringing", "ours", [["Contact", "<sip:a@b>"]]);
  assert.deepEqual(
    reply.headers.map(([name]) => name),
    ["v", "f", "i", "CSeq", "To", "Contact"],
  );
  assert.equal(header(reply, "To"), "<sip:page@rusterisk.invalid>;tag=ours");
  const again = parse(write(reply));
  assert.ok(again);
  assert.equal(header(replyTo(again, 200, "OK", "other"), "To"), header(reply, "To"));
  assert.equal(header(replyTo(request, 200, "OK", null), "To"), "<sip:page@rusterisk.invalid>");
  assert.equal(write(reply).split("\r\n")[0], "SIP/2.0 180 Ringing");
});
