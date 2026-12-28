// A browser and an engine that are made up, so that the phone can be tried in Node. The test is the
// engine: it reads what the page sends and says what an engine would say.

import assert from "node:assert/strict";
import {
  type Call,
  createPhone,
  type Options,
  type Phone,
  type Ticket,
  type World,
} from "../src/phone.ts";
import { header, type Message, parse, replyTo, tagOf, write } from "../src/sip.ts";

export const DEVICE = "0123456789abcdef0123456789abcdef";
export const ENGINE = "<sip:engine@rusterisk.invalid>";
export const BEN = '"Ben" <sip:102@rusterisk.invalid>;tag=their';

/** Lets everything happen that waits for nothing but its turn. */
export const settled = () => new Promise<void>((resolve) => setImmediate(resolve));

export class Socket {
  url: string;
  protocols: string[];
  sent: Message[] = [];
  /** What the page has asked to find out whether the engine is still there. */
  looks: Message[] = [];
  /** Nobody is at the other end any more, and the browser has not noticed. */
  isDead = false;
  /** Null while it is open. */
  closedWith: number | null = null;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onclose: ((event: { code: number }) => void) | null = null;

  constructor(url: string, protocols: string[]) {
    this.url = url;
    this.protocols = protocols;
  }

  send(text: string): void {
    const message = parse(text);
    assert.ok(message, `the page sent something that is no SIP: ${text}`);
    if (message.method !== "OPTIONS") {
      this.sent.push(message);
      return;
    }
    // An engine answers that by itself, so no test has to.
    this.looks.push(message);
    if (this.isDead) return;
    queueMicrotask(() => this.says(replyTo(message, 200, "OK", null)));
  }

  close(code = 1000): void {
    this.closedWith = code;
  }

  /** The engine says something. */
  says(message: Message): void {
    this.onmessage?.({ data: write(message) });
  }

  /** The connection ends without the page having asked for it. */
  drops(code = 1006): void {
    this.onclose?.({ code });
  }
}

export class Track {
  enabled = true;
  readyState = "live";
  copies: Track[] = [];
  onended: (() => void) | null = null;

  clone(): Track {
    const copy = new Track();
    this.copies.push(copy);
    return copy;
  }

  stop(): void {
    this.readyState = "ended";
  }

  /** The headset is pulled out, or the person takes the microphone back. Nobody has stopped it. */
  ends(): void {
    this.readyState = "ended";
    for (const copy of this.copies) copy.readyState = "ended";
    this.onended?.();
  }
}

export class Microphone {
  id: string | null;
  track = new Track();

  constructor(id: string | null) {
    this.id = id;
  }

  getAudioTracks(): Track[] {
    return [this.track];
  }

  getTracks(): Track[] {
    return [this.track];
  }
}

interface Described {
  type: string;
  sdp?: string;
}

/** The one stream of sound that a call has. */
export class Sound {
  direction = "sendrecv";
  preferred: { mimeType: string }[] = [];

  setCodecPreferences(codecs: { mimeType: string }[]): void {
    this.preferred = codecs;
  }
}

export class Peer {
  signalingState = "stable";
  connectionState = "new";
  iceConnectionState = "new";
  localDescription: Described | null = null;
  /** What the engine has said about the sound, in its order. */
  remote: Described[] = [];
  isClosed = false;
  /** The keys that were pressed. */
  keys: string[] = [];
  sound = new Sound();
  tracks: Track[] = [];
  /** The browser takes its time with what the engine says about the sound. */
  takesLong = false;
  /** Something that happens while the browser changes over to another microphone. */
  whileReplacing: (() => void) | null = null;
  /** The browser cannot answer what the engine offers. */
  cannotAnswer = false;
  /** Its sender takes no keys, such as one whose sound has gone. */
  takesNoKeys = false;
  private waits: (() => void)[] = [];
  ontrack: ((event: { streams: unknown[]; track: unknown }) => void) | null = null;
  onconnectionstatechange: (() => void) | null = null;
  oniceconnectionstatechange: (() => void) | null = null;
  private offers = 0;

  addTrack(track: Track): void {
    this.tracks.push(track);
  }

  getTransceivers(): Sound[] {
    return this.tracks.length > 0 ? [this.sound] : [];
  }

  getSenders(): unknown[] {
    return this.tracks.map((track, place) => ({
      track,
      dtmf: {
        insertDTMF: (keys: string) => {
          if (this.takesNoKeys) throw new Error("It cannot send them.");
          this.keys.push(keys);
        },
      },
      replaceTrack: async (next: Track) => {
        this.whileReplacing?.();
        if (this.isClosed) throw new Error("It is closed.");
        // As in a browser: the sender has the next one only once it has changed over.
        await Promise.resolve();
        this.tracks[place] = next;
      },
    }));
  }

  async createOffer(options?: { iceRestart?: boolean }): Promise<Described> {
    this.offers += 1;
    const way = options?.iceRestart ? ", a new way" : "";
    return { type: "offer", sdp: `offer ${this.offers}, ${this.sound.direction}${way}` };
  }

  async createAnswer(): Promise<Described> {
    if (this.cannotAnswer) throw new Error("It knows nothing of what is offered.");
    return { type: "answer", sdp: `answer to: ${this.remote.at(-1)?.sdp}` };
  }

  async setLocalDescription(described: Described): Promise<void> {
    if (this.isClosed) throw new Error("It is closed.");
    if (described.type === "rollback") {
      this.signalingState = "stable";
      return;
    }
    this.localDescription = described;
    this.signalingState = described.type === "offer" ? "have-local-offer" : "stable";
  }

  async setRemoteDescription(described: Described): Promise<void> {
    if (this.isClosed) throw new Error("It is closed.");
    if (described.type === "rollback") {
      this.signalingState = "stable";
      return;
    }
    if (described.sdp === "nonsense") throw new Error("This is no description of sound.");
    if (this.takesLong) await new Promise<void>((resolve) => this.waits.push(resolve));
    this.remote.push(described);
    const states: Record<string, string> = {
      offer: "have-remote-offer",
      pranswer: "have-remote-pranswer",
    };
    this.signalingState = states[described.type] ?? "stable";
  }

  close(): void {
    this.isClosed = true;
  }

  /** The browser is done with what it took its time for. */
  goesOn(): void {
    for (const resolve of this.waits.splice(0)) resolve();
  }

  /** The sound finds its way, loses it, or never finds one. */
  becomes(state: "connected" | "disconnected" | "failed"): void {
    this.connectionState = state;
    this.iceConnectionState = state;
    this.onconnectionstatechange?.();
    this.oniceconnectionstatechange?.();
  }

  /** Sound comes from the engine. */
  hears(): void {
    this.ontrack?.({ streams: ["their sound"], track: "their track" });
  }
}

export class Player {
  src = "";
  loop = false;
  autoplay = false;
  srcObject: unknown = null;
  sink: string | null = null;
  muted = false;
  isPlaying = false;
  /** The browser lets nothing play before the person has clicked something. */
  isAllowed: boolean;

  constructor(isAllowed: boolean) {
    this.isAllowed = isAllowed;
  }

  async play(): Promise<void> {
    if (!this.isAllowed) {
      const error = new Error("The person has not clicked anything yet.");
      error.name = "NotAllowedError";
      throw error;
    }
    this.isPlaying = true;
  }

  pause(): void {
    this.isPlaying = false;
  }

  async setSinkId(id: string): Promise<void> {
    this.sink = id;
  }
}

const CODECS: [string, number][] = [
  ["audio/opus", 48000],
  ["audio/PCMU", 8000],
  ["audio/telephone-event", 48000],
  ["audio/telephone-event", 8000],
  ["audio/PCMA", 8000],
];

const DEVICES: [string, string, string][] = [
  ["audioinput", "m1", "Headset"],
  ["audiooutput", "s1", "Headset"],
  ["audiooutput", "s2", "Speakers"],
  ["videoinput", "v1", "Camera"],
];

interface Timer {
  at: number;
  act: () => void;
}

/** One page with a phone, and what the engine and the browser see of it. */
export class Page {
  sockets: Socket[] = [];
  peers: Peer[] = [];
  players: Player[] = [];
  microphones: Microphone[] = [];
  /** What the page has said in its sound checks. */
  checks: Message[] = [];
  /** How many tickets the page has asked its server for. */
  tickets = 0;
  /** What the server of the other system does when it is asked. */
  server: () => Promise<unknown> = async () => this.ticket();
  hasMicrophone = true;
  /** A microphone that was there once and is not plugged in now. */
  missing: string | null = null;
  playsAtOnce = true;
  phone: Phone;
  private timers: Timer[] = [];
  private now = 0;
  private count = 0;
  private onLeave: (() => void)[] = [];
  private onOnline: (() => void)[] = [];
  private onShown: (() => void)[] = [];

  constructor(options: Partial<Options> = {}) {
    const world: World = {
      socket: (url, protocols) => {
        const socket = new Socket(url, protocols);
        this.sockets.push(socket);
        return socket as unknown as WebSocket;
      },
      peer: () => {
        const peer = new Peer();
        this.peers.push(peer);
        return peer as unknown as RTCPeerConnection;
      },
      codecs: () => CODECS.map(([mimeType, clockRate]) => ({ mimeType, clockRate })),
      microphone: async (id) => {
        if (!this.hasMicrophone) throw new Error("The person does not allow it.");
        if (id !== null && id === this.missing) throw new Error("There is no such microphone.");
        const microphone = new Microphone(id);
        this.microphones.push(microphone);
        return microphone as unknown as MediaStream;
      },
      devices: async () =>
        DEVICES.map(([kind, deviceId, label]) => ({ kind, deviceId, label }) as MediaDeviceInfo),
      player: () => {
        const player = new Player(this.playsAtOnce);
        this.players.push(player);
        return player as unknown as HTMLAudioElement;
      },
      random: () => {
        this.count += 1;
        return `r${this.count}`;
      },
      later: (act, milliseconds) => {
        const timer = { at: this.now + milliseconds, act };
        this.timers.push(timer);
        return () => {
          this.timers = this.timers.filter((one) => one !== timer);
        };
      },
      onLeave: (act) => {
        this.onLeave.push(act);
      },
      onOnline: (act) => {
        this.onOnline.push(act);
      },
      onShown: (act) => {
        this.onShown.push(act);
      },
    };
    this.phone = createPhone({ ticket: () => this.asked(), ...options }, world);
  }

  private asked(): Promise<Ticket> {
    this.tickets += 1;
    return this.server() as Promise<Ticket>;
  }

  /** What Rusterisk has answered the server of the other system. */
  ticket(): Ticket {
    return {
      ticket: `ticket-${this.tickets}`,
      expires_at: "2026-12-26T01:00:00Z",
      ws_url: "wss://phones.example/ws",
      device: DEVICE,
      extension: "101",
      name: "Anna",
    };
  }

  get socket(): Socket {
    const socket = this.sockets.at(-1);
    assert.ok(socket, "the page has opened no connection");
    return socket;
  }

  get peer(): Peer {
    const peer = this.peers.at(-1);
    assert.ok(peer, "no call has any sound");
    return peer;
  }

  get status(): string {
    return this.phone.state.status;
  }

  /** A call as the page shows it now. */
  shows(id: string): Call {
    const call = this.phone.state.calls.find((one) => one.id === id);
    assert.ok(call, "the page does not show this call");
    return call;
  }

  /** Time passes, and what was to happen in it happens in its order. */
  async passes(milliseconds: number): Promise<void> {
    const end = this.now + milliseconds;
    for (;;) {
      const due = this.timers.filter((one) => one.at <= end).sort((a, b) => a.at - b.at)[0];
      if (!due) break;
      this.timers = this.timers.filter((one) => one !== due);
      this.now = due.at;
      due.act();
      await settled();
    }
    this.now = end;
    await settled();
  }

  /** The person closes the page. */
  isClosed(): void {
    for (const act of this.onLeave) act();
  }

  /** The network is back. */
  isOnline(): void {
    for (const act of this.onOnline) act();
  }

  /** The person looks at the page again, after another tab or after the machine has slept. */
  isShown(): void {
    for (const act of this.onShown) act();
  }

  /** The newest request of that kind that the page has sent on its newest connection. */
  sent(method: string): Message {
    const found = this.socket.sent.filter((message) => message.method === method).at(-1);
    assert.ok(found, `the page has sent no ${method}`);
    return found;
  }

  /** How many requests of that kind the page has sent on its newest connection. */
  howMany(method: string): number {
    return this.socket.sent.filter((message) => message.method === method).length;
  }

  /** The newest reply of the page with that code. */
  replied(code: number): Message {
    const found = this.socket.sent.filter((message) => message.code === code).at(-1);
    assert.ok(found, `the page has replied no ${code}`);
    return found;
  }

  /** The engine answers the newest request of that kind. */
  async answers(
    method: string,
    code: number,
    more: [string, string][] = [],
    body = "",
  ): Promise<void> {
    const tag = code > 100 && method !== "REGISTER" ? "engine" : null;
    this.socket.says(replyTo(this.sent(method), code, "It says so", tag, more, body));
    await settled();
  }

  /** The newest change that the page has asked for in that call, such as a hold. */
  change(call: string): Message {
    const isIt = (message: Message) =>
      message.method === "INVITE" && header(message, "Call-ID") === call;
    const found = this.socket.sent.filter(isIt).at(-1);
    assert.ok(found, `the page has asked for no change in ${call}`);
    assert.ok(tagOf(header(found, "To") ?? ""), `what the page sent last in ${call} began it`);
    return found;
  }

  /** The engine says what it thinks of that change. */
  async agrees(call: string, code = 200, body = "their answer to the hold"): Promise<void> {
    this.socket.says(replyTo(this.change(call), code, "It says so", "engine", [], body));
    await settled();
  }

  /** The connection is there, sound gets through, and the engine takes the page as a phone. */
  async connects(): Promise<void> {
    await this.opens();
    // Only where the page does not know its network yet.
    if (this.howMany("INVITE") > 0) await this.hasSound();
    await this.answers("REGISTER", 200);
  }

  /** The connection is there, and the page says the first thing. */
  async opens(): Promise<void> {
    await settled();
    this.socket.onopen?.();
    await settled();
  }

  /**
   * The engine answers the sound check, and its sound gets to the page, which then hangs up. What
   * the page has said and made for it is put aside, so that a test sees only what comes after it.
   */
  async hasSound(): Promise<void> {
    const check = this.sent("INVITE");
    assert.equal(header(check, "To"), "<sip:*99@rusterisk.invalid>");
    await this.answers("INVITE", 200, [["Contact", ENGINE]], "the tone");
    this.peer.becomes("connected");
    await settled();
    await this.answers("BYE", 200);
    const isOfCheck = (message: Message) => header(message, "Call-ID") === header(check, "Call-ID");
    this.checks.push(...this.socket.sent.filter(isOfCheck));
    this.socket.sent = this.socket.sent.filter((message) => !isOfCheck(message));
    const peer = this.peers.pop();
    assert.equal(peer?.isClosed, true);
  }

  /** A phone that is ready. */
  static async ready(options: Partial<Options> = {}): Promise<Page> {
    const page = new Page(options);
    const starting = page.phone.start();
    await page.connects();
    await starting;
    assert.equal(page.status, "ready");
    return page;
  }

  /** The page calls somebody who answers. */
  async talksTo(number: string): Promise<string> {
    const made = this.phone.call(number);
    assert.equal(made.type, "call");
    await settled();
    await this.answers("INVITE", 200, [["Contact", ENGINE]], "their answer");
    return made.type === "call" ? made.id : "";
  }

  /** Somebody calls the page. */
  async isCalled(call = "c1", from = BEN, body = "their offer"): Promise<string> {
    this.socket.says(invite(call, from, body));
    await settled();
    const id = this.phone.state.calls.at(-1)?.id;
    assert.ok(id, "the page shows no call");
    return id;
  }

  /**
   * The engine asks for something inside a call. `about` is something that the page has sent in that
   * call: in a request of the page the engine is the one in `To`, and in a reply the one in `From`.
   */
  async asks(
    method: string,
    about: Message,
    more: [string, string][] = [],
    body = "",
  ): Promise<void> {
    const [from, to] = about.code === undefined ? ["To", "From"] : ["From", "To"];
    assert.ok(tagOf(header(about, from) ?? ""), "the engine has no tag in this call yet");
    this.socket.says({
      method,
      uri: `sip:${DEVICE}@page.invalid;transport=ws`,
      headers: [
        ["Via", `SIP/2.0/WSS rusterisk.invalid;branch=z9hG4bK${method}${this.socket.sent.length}`],
        ["From", header(about, from) ?? ""],
        ["To", header(about, to) ?? ""],
        ["Call-ID", header(about, "Call-ID") ?? ""],
        ["CSeq", `7 ${method}`],
        ...more,
      ],
      body,
    });
    await settled();
  }
}

/** How the engine begins a call to the page. */
export function invite(call: string, from: string, body = "their offer"): Message {
  return {
    method: "INVITE",
    uri: `sip:${DEVICE}@page.invalid;transport=ws`,
    headers: [
      ["Via", `SIP/2.0/WSS rusterisk.invalid;branch=z9hG4bK${call}`],
      ["From", from],
      ["To", `<sip:${DEVICE}@rusterisk.invalid>`],
      ["Call-ID", call],
      ["CSeq", "1 INVITE"],
      ["Contact", ENGINE],
      ["X-Rusterisk-Call", `record of ${call}`],
    ],
    body,
  };
}

/** Something that the engine asks outside of any call that the page knows. */
export function alone(method: string, call = "x1"): Message {
  return {
    method,
    uri: `sip:${DEVICE}@page.invalid;transport=ws`,
    headers: [
      ["Via", `SIP/2.0/WSS rusterisk.invalid;branch=z9hG4bK${method}${call}`],
      ["From", "<sip:engine@rusterisk.invalid>;tag=their"],
      ["To", `<sip:${DEVICE}@rusterisk.invalid>`],
      ["Call-ID", call],
      ["CSeq", `1 ${method}`],
    ],
    body: "",
  };
}

/** The engine takes a call back that it has begun. */
export function cancel(call: string, from: string, more: [string, string][] = []): Message {
  const began = invite(call, from, "");
  const headers = began.headers.filter(([name]) => name !== "Contact" && name !== "CSeq");
  return { ...began, method: "CANCEL", headers: [...headers, ["CSeq", "1 CANCEL"], ...more] };
}
