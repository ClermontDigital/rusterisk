// A phone in a page. It holds no password: before each connection it asks the page's own server for
// a ticket, and that server asks Rusterisk. docs/ARCHITECTURE.md, "Calls in the browser", says what
// the engine does with it.

import {
  addressFor,
  addressOf,
  branchOf,
  COOKIE,
  dialled,
  header,
  isEmergency,
  isHidden,
  type Message,
  nameOf,
  OFFICE,
  parse,
  replyTo,
  sequenceOf,
  tagOf,
  userOf,
  write,
} from "./sip.ts";

/** What the page's own server answers when the page asks it for a ticket. */
export interface Ticket {
  /** Works once, for one connection, for a minute. */
  ticket: string;
  expires_at: string;
  ws_url: string;
  /** What this page is called as a phone. */
  device: string;
  extension: string;
  name: string;
}

export type Status =
  /** Nobody has started it. */
  | "off"
  | "connecting"
  /** It can call, and it rings. */
  | "ready"
  /** Somebody has stopped it. It does not ring. */
  | "away"
  /** A newer page of the same person is the phone now. This one does not come back by itself. */
  | "elsewhere"
  /** The browser gives it no microphone. */
  | "no_microphone"
  /** The network lets no sound through, so it does not ring, and other phones can. */
  | "network_blocked"
  /** It gets no ticket, or the engine does not take it. It keeps trying, slowly. */
  | "refused";

/** Why a call is over. */
export type End =
  | "hung_up"
  | "ended"
  | "busy"
  | "no_answer"
  | "not_found"
  | "refused"
  /** A limit of the phone system is reached. */
  | "limit"
  /** This kind of number, or its country, is closed. */
  | "not_open"
  | "missed"
  /** Another phone of the same person has taken it. */
  | "elsewhere"
  | "transferred"
  | "no_sound"
  | "failed";

export interface Call {
  /** Of this page, and there at once. */
  id: string;
  /** Its name in the phone system, as soon as the engine has said it. */
  record: string | null;
  direction: "in" | "out";
  /** Whom it is with. Empty for a caller who hides their number. */
  number: string;
  name: string | null;
  /** `ringing`: this page rings, or the phone that it has called does. */
  state: "calling" | "ringing" | "talking" | "held" | "ended";
  muted: boolean;
  why: End | null;
}

export interface PhoneState {
  status: Status;
  /** The browser plays no sound until the person has clicked something. `start()` in a click helps. */
  needs_click: boolean;
  /** Who this phone is, once a ticket has said it. */
  extension: string | null;
  name: string | null;
  calls: Call[];
}

export interface AudioDevice {
  id: string;
  label: string;
}

export interface AudioDevices {
  microphones: AudioDevice[];
  speakers: AudioDevice[];
}

export interface ChosenDevices {
  microphone: string;
  /** Where the other person is heard. */
  speaker: string;
  /** Where it rings. */
  ringer: string;
}

export interface Options {
  /** Asks the page's own server, before every connection. */
  ticket: () => Promise<Ticket>;
  /** The address of a sound that plays while it rings. Without it, the page rings by itself. */
  ringtone?: string;
}

export interface Phone {
  /** Microphone and sign in. Also brings it back after `stop()`, and from `elsewhere`. */
  start(): Promise<void>;
  /** Away: it does not ring any more. Calls that are up go on. */
  stop(): void;
  readonly state: PhoneState;
  /** The answer takes the listener away again. */
  onChange(listener: (state: PhoneState) => void): () => void;
  /** A number for help in an emergency is never dialled: the page has to say so. */
  call(number: string): { type: "call"; id: string } | { type: "emergency" };
  answer(id: string): void;
  hangUp(id: string): void;
  mute(id: string, on: boolean): void;
  hold(id: string, on: boolean): Promise<void>;
  keypad(id: string, digits: string): void;
  /** Gives the call to a number, without asking there first. */
  transfer(id: string, to: string): Promise<void>;
  /** Joins two calls of this page, and leaves both. */
  transferTo(id: string, other: string): Promise<void>;
  devices(): Promise<AudioDevices>;
  use(devices: Partial<ChosenDevices>): Promise<void>;
  /**
   * What was chosen with `use()` and still holds. A microphone that `start()` could not open is
   * no longer in it: the phone has taken the one that the browser gives.
   */
  readonly chosen: Partial<ChosenDevices>;
}

/** What a phone needs of the browser. A test gives it something else. */
export interface World {
  socket(url: string, protocols: string[]): WebSocket;
  peer(): RTCPeerConnection;
  /** The kinds of sound that the browser knows. */
  codecs(): RTCRtpCodec[];
  microphone(id: string | null): Promise<MediaStream>;
  devices(): Promise<MediaDeviceInfo[]>;
  /** Something that plays sound. */
  player(): HTMLAudioElement;
  /** 16 letters and digits that nobody can guess. */
  random(): string;
  /** The answer stops it. */
  later(act: () => void, milliseconds: number): () => void;
  /** The page is closed or loaded again. */
  onLeave(act: () => void): void;
  /** The network is back. */
  onOnline(act: () => void): void;
  /** The person sees the page again: its tab is in front, or the browser has brought it back. */
  onShown(act: () => void): void;
}

/** The phone system has said no to something that we asked of it. */
class Refused extends Error {
  readonly code: number;

  constructor(code: number | undefined) {
    super(`The phone system said ${code}.`);
    this.code = code ?? 0;
  }
}

/** How many calls a page can have at once. One more is busy. */
const MOST_CALLS = 4;
/** How long an ended call stays in the list, so that the page can say why it ended. */
const SHOWN_AFTER_END = 4_000;
/** Seconds between two tries to connect. The last one stays. */
const TRIES = [1, 2, 5, 10, 30, 60];
/** After so many connections that never opened, the engine has most likely refused us. */
const REFUSED_AFTER = 3;
/** How long a request waits for its reply. A call can ring for minutes. */
const PATIENCE = 32_000;
const PATIENCE_CALL = 200_000;
/** How long the server of the page has for a ticket. One that never answers must not be the end. */
const TICKET_WITHIN = 15_000;
/**
 * When both sides ask for a change of one call at once, both hear 491. Whoever began the call asks
 * again after 2.1 to 4 seconds, and the other one within 2 (RFC 3261, 14.1).
 */
const AGAIN_AFTER = { out: 3_000, in: 1_000 };
/** A call that is answered and has no sound after this long is over. */
const NO_SOUND_AFTER = 10_000;
/** What a page dials to find out whether sound gets through. The engine answers it by itself. */
const SOUND_CHECK = "*99";
/**
 * A network that has let no sound through by then lets none through. A call waits as long for its
 * sound, and the engine plays its tone for as long.
 */
const SOUND_WITHIN = NO_SOUND_AFTER;
/** How long the sound may be gone before it looks for a new way. */
const NEW_WAY_AFTER = 3_000;
/** A connection that has held for this long was a good one, and the next try comes soon again. */
const STEADY_AFTER = 30_000;
/**
 * How often the page asks the engine whether it is still there, and how long the reply may take.
 * A connection can be dead without the browser saying so, after sleep or on another network.
 */
const ASKS_EVERY = 25_000;
const ASKS_FOR = 5_000;
/**
 * For this long the page tries to tell the engine of a call that ended here while there was no
 * way to say so. Without the page, the engine has ended the call by itself before that.
 */
const UNSAID_FOR = 60_000;
/** Our code for leaving (docs/ARCHITECTURE.md), and the engine's for a newer page. */
const LEFT = 4000;
const REPLACED = 4001;
const ALLOW = "INVITE, ACK, CANCEL, BYE, OPTIONS, NOTIFY";
const AGENT = "rusterisk-phone/0.1";
/** The kinds of sound that the engine carries: G.711, and the keys of the keypad. */
const CARRIED = ["audio/pcma", "audio/pcmu", "audio/telephone-event"];

interface Live extends Call {
  callId: string;
  /** `From` and `To` as we write them in a request, with the tags that are known. */
  ours: string;
  theirs: string;
  /** Where requests of this call go. */
  target: string;
  sequence: number;
  /** What began it, until it has its last reply: their request, or ours. */
  invite: Message | null;
  /** The engine has said something to our request, so it can be taken back (RFC 3261, 9.1). */
  isHeard: boolean;
  /** The person has given it up before anybody answered. Its last reply is still to come. */
  isTakenBack: boolean;
  isCancelSent: boolean;
  peer: RTCPeerConnection | null;
  track: MediaStreamTrack | null;
  player: HTMLAudioElement | null;
  /** Something about its sound is being agreed on. */
  isChanging: boolean;
  /** We have made the offer in a reply, and their answer comes with the `ACK`. */
  awaitsAnswer: boolean;
  hadSound: boolean;
  isTransferred: boolean;
  /** The call that goes with this one if the engine joins the two. */
  joins: Live | null;
  /** The sound check, which the page makes by itself and shows to nobody. */
  isCheck: boolean;
  /** The engine has answered it. */
  wasAnswered: boolean;
  /** Something that waits to hear how it fares: sound has come, or it is over. */
  told: (() => void) | null;
}

interface Waiting {
  reply(message: Message): void;
  fail(error: Error): void;
}

/** What the browser itself gives a phone. */
export function browser(): World {
  return {
    socket: (url, protocols) => new WebSocket(url, protocols),
    peer: () => new RTCPeerConnection({ bundlePolicy: "max-bundle", rtcpMuxPolicy: "require" }),
    codecs: () => RTCRtpReceiver.getCapabilities?.("audio")?.codecs ?? [],
    microphone: (id) =>
      navigator.mediaDevices.getUserMedia({
        audio: id === null ? true : { deviceId: { exact: id } },
      }),
    devices: () => navigator.mediaDevices.enumerateDevices(),
    player: () => new Audio(),
    random: () => {
      const bytes = crypto.getRandomValues(new Uint8Array(8));
      return [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
    },
    later: (act, milliseconds) => {
      const timer = setTimeout(act, milliseconds);
      return () => clearTimeout(timer);
    },
    onLeave: (act) => addEventListener("pagehide", act),
    onOnline: (act) => addEventListener("online", act),
    onShown: (act) => {
      addEventListener("pageshow", act);
      document.addEventListener("visibilitychange", () => {
        if (document.visibilityState === "visible") act();
      });
    },
  };
}

function isTicket(value: unknown): value is Ticket {
  if (typeof value !== "object" || value === null) return false;
  const { ticket, ws_url, device } = value as Record<string, unknown>;
  // Both go into headers as they are.
  const isPlain = (it: unknown) => typeof it === "string" && /^[A-Za-z0-9_.-]{1,128}$/.test(it);
  return isPlain(ticket) && isPlain(device) && typeof ws_url === "string" && ws_url !== "";
}

export function createPhone(options: Options, world: World = browser()): Phone {
  let status: Status = "off";
  let needsClick = false;
  let ticket: Ticket | null = null;
  /** Whether somebody wants it to ring. */
  let isWanted = false;
  let socket: WebSocket | null = null;
  let isOpen = false;
  /** The engine has taken this connection as our phone. */
  let isRegistered = false;
  let isAsking = false;
  /** Sound has got through on this network, so nobody has to try that again. */
  let hasSound = false;
  let tries = 0;
  let unopened = 0;
  let stopTrying: (() => void) | null = null;
  /** The next question whether the engine is still there. */
  let stopLooking: (() => void) | null = null;
  let isLooking = false;
  let microphone: MediaStream | null = null;
  /** The person is being asked for it. */
  let opening: Promise<MediaStream> | null = null;
  /** The last time that the calls changed over to another microphone. */
  let carrying: Promise<void> = Promise.resolve();
  let chosen: Partial<ChosenDevices> = {};
  let ringer: HTMLAudioElement | null = null;
  const calls: Live[] = [];
  const waiting = new Map<string, Waiting>();
  /** Calls that are over here and that the engine has not heard of, each with what forgets it. */
  const unsaid = new Map<Live, () => void>();
  const listeners = new Set<(state: PhoneState) => void>();
  /** What this page calls itself in `Via` and `Contact`. Nobody can look it up (RFC 7118, 5). */
  const host = `${world.random()}.invalid`;
  const registration = { callId: world.random(), tag: world.random(), sequence: 0 };
  let state = snapshot();

  function snapshot(): PhoneState {
    return {
      status,
      needs_click: needsClick,
      extension: ticket?.extension ?? null,
      name: ticket?.name ?? null,
      calls: shown().map(({ id, record, direction, number, name, state, muted, why }) => ({
        id,
        record,
        direction,
        number,
        name,
        state,
        muted,
        why,
      })),
    };
  }

  function changed(): void {
    state = snapshot();
    ring();
    for (const listener of [...listeners]) {
      try {
        listener(state);
      } catch (error) {
        // The phone goes on. Otherwise a mistake of the page would keep it from coming back.
        console.error("A listener of the phone has thrown.", error);
      }
    }
  }

  function become(next: Status): void {
    release();
    if (status === next) return;
    status = next;
    changed();
  }

  /**
   * Gives the microphone back once nobody can be rung here and no call is up, so that the sign of
   * the browser for it goes out. `start()` opens it again.
   */
  function release(): void {
    if (isWanted || microphone === null || calls.some((call) => call.state !== "ended")) return;
    for (const track of microphone.getTracks()) track.stop();
    microphone = null;
  }

  /** Opens a microphone, and hears when it goes: a headset is pulled out, or the person takes it back. */
  /** Takes this microphone as the one that was chosen, or none. */
  function choose(microphone: string | undefined): void {
    const { microphone: _, ...others } = chosen;
    chosen = microphone === undefined ? others : { ...others, microphone };
  }

  async function openMicrophone(id: string | null): Promise<MediaStream> {
    const stream = await world.microphone(id);
    for (const track of stream.getAudioTracks()) track.onended = () => gone(stream);
    return stream;
  }

  /** The microphone that the phone has is there no more. */
  function gone(stream: MediaStream): void {
    if (microphone !== stream) return;
    // A phone that rings and is not heard is worse than one that does not ring.
    microphone = null;
    for (const call of calls) {
      if (call.direction !== "in" || call.state !== "ringing") continue;
      // Whoever answered it here would not be heard. Another phone or the mailbox takes it.
      if (call.invite !== null) {
        say(ringing(call, call.invite, 480, "Temporarily Unavailable"));
      }
      finish(call, "missed");
    }
    if (!isWanted) return;
    isWanted = false;
    if (socket !== null && isOpen) void register(false);
    become("no_microphone");
    leaveIfDone();
  }

  const hasEnded = (stream: MediaStream) =>
    stream.getAudioTracks().every((track) => track.readyState === "ended");

  /**
   * Puts a copy of this microphone into every call that is up, in the place of the copy that the
   * call has. A call whose microphone has gone is heard again by that.
   */
  function carryOver(stream: MediaStream): Promise<void> {
    // One at a time. A browser gives a sender its next copy only when it has changed over, so
    // two that changed over together would each take the copy of before for the one to replace.
    carrying = carrying.then(() => carried(stream));
    return carrying;
  }

  async function carried(stream: MediaStream): Promise<void> {
    const source = stream.getAudioTracks()[0];
    for (const call of live()) {
      const old = call.track;
      if (isOver(call) || !old || !source) continue;
      const track = source.clone();
      // It says nothing until it is known what the call wants now: the person may mute it, or
      // the call may end, while the browser changes over.
      track.enabled = false;
      const sender = call.peer?.getSenders().find((sender) => sender.track === old);
      try {
        await sender?.replaceTrack(track);
      } catch {
        // The browser refuses, or the call is on its way out. The call keeps what it has.
        track.stop();
        continue;
      }
      if (call.track !== old || isOver(call)) {
        track.stop();
        continue;
      }
      old.stop();
      call.track = track;
      sounds(call);
    }
  }

  const isOver = (call: Live) => call.state === "ended";
  /** The calls of the person. The sound check is none of them. */
  function shown(): Live[] {
    return calls.filter((call) => !call.isCheck);
  }
  const live = () => calls.filter((call) => !isOver(call));
  const found = (id: string) => shown().find((call) => call.id === id && call.state !== "ended");

  // --- The connection ---

  /** A phone that is away keeps its connection for as long as it has a call. */
  const needsConnection = () => isWanted || live().length > 0 || unsaid.size > 0;

  async function newTicket(): Promise<Ticket | null> {
    isAsking = true;
    let stop = () => {};
    try {
      const late = new Promise<null>((resolve) => {
        stop = world.later(() => resolve(null), TICKET_WITHIN);
      });
      const fresh: unknown = await Promise.race([options.ticket(), late]);
      return isTicket(fresh) ? fresh : null;
    } catch {
      // The other system does not let this person call, or cannot be reached. Both can change.
      return null;
    } finally {
      stop();
      isAsking = false;
    }
  }

  async function connect(): Promise<void> {
    stopTrying?.();
    stopTrying = null;
    if (socket !== null || isAsking || !needsConnection()) return;
    if (isWanted) become("connecting");
    const fresh = await newTicket();
    if (socket !== null || !needsConnection()) return;
    let opened: WebSocket;
    try {
      if (fresh === null) throw new Error("There is no ticket.");
      opened = world.socket(fresh.ws_url, ["sip", `rusterisk.ticket.${fresh.ticket}`]);
    } catch {
      if (isWanted) become("refused");
      return tryLater();
    }
    ticket = fresh;
    socket = opened;
    isOpen = false;
    isRegistered = false;
    opened.onopen = () => {
      if (socket !== opened) return;
      isOpen = true;
      stopLooking = world.later(() => void look(), ASKS_EVERY);
      void comeIn();
    };
    opened.onmessage = (event) => {
      if (socket === opened && typeof event.data === "string") receive(event.data);
    };
    opened.onclose = (event) => {
      if (socket === opened) closed(event.code);
    };
    changed();
  }

  function closed(code: number): void {
    const wasRegistered = isRegistered;
    socket = null;
    isOpen = false;
    isRegistered = false;
    lookNoMore();
    for (const [key, one] of [...waiting]) {
      waiting.delete(key);
      one.fail(new Error("The connection to the phone system was lost."));
    }
    // A call that nobody has answered yet cannot be taken up again on another connection.
    for (const call of live()) {
      if (call.state === "calling" || call.state === "ringing") finish(call, "failed");
    }
    if (code === REPLACED) {
      // A newer page is the phone now. The engine waits with this for the end of our last call.
      isWanted = false;
      for (const call of live()) finish(call, "ended");
      // The engine has ended what this page had before it let the newer one in.
      for (const call of [...unsaid.keys()]) forget(call);
      become("elsewhere");
      return;
    }
    if (!needsConnection()) return;
    if (!wasRegistered) unopened += 1;
    if (isWanted) become(unopened >= REFUSED_AFTER ? "refused" : "connecting");
    tryLater();
  }

  /** A connection on which the engine does not take us is of no use. */
  function giveUp(): void {
    const open = socket;
    if (open === null) return;
    closed(1000);
    open.close();
  }

  /**
   * Asks the engine whether it is still there, now and then again. The engine asks as well, but a
   * page cannot see that, and after sleep or on another network a browser can show a connection
   * as open for minutes that nobody answers on. In that time the person would be rung on no page.
   */
  async function look(): Promise<void> {
    const used = socket;
    lookNoMore();
    if (used === null || !isOpen || ticket === null) return;
    if (!isLooking) {
      isLooking = true;
      const who = `<sip:${ticket.device}@${OFFICE}>`;
      const request: Message = {
        method: "OPTIONS",
        uri: `sip:${OFFICE}`,
        headers: [
          ["Via", via()],
          ["Max-Forwards", "70"],
          ["From", `${who};tag=${world.random()}`],
          ["To", `<sip:${OFFICE}>`],
          ["Call-ID", world.random()],
          ["CSeq", "1 OPTIONS"],
          ["User-Agent", AGENT],
        ],
        body: "",
      };
      try {
        // Any reply will do.
        await ask(request, undefined, ASKS_FOR);
      } catch {
        if (socket === used) giveUp();
      } finally {
        isLooking = false;
      }
    }
    if (socket !== used) return;
    // Whoever asked meanwhile has set the next time as well.
    lookNoMore();
    stopLooking = world.later(() => void look(), ASKS_EVERY);
  }

  function lookNoMore(): void {
    stopLooking?.();
    stopLooking = null;
  }

  function tryLater(): void {
    stopTrying?.();
    const seconds = TRIES[Math.min(tries, TRIES.length - 1)] ?? 60;
    tries += 1;
    stopTrying = world.later(() => void connect(), seconds * 1000);
  }

  /**
   * Says that the person wants to be rung, once sound has got through on this network. Otherwise a
   * caller would be the first to find out, and would hear nothing.
   */
  async function comeIn(): Promise<void> {
    const used = socket;
    if (isWanted && !hasSound) {
      const gets = await checkSound();
      if (socket !== used) return;
      if (gets === false && isWanted) {
        // It has not said that it is here, so there is nothing to take back.
        isWanted = false;
        become("network_blocked");
        leaveIfDone();
        return;
      }
      hasSound = gets === true;
    }
    await register(isWanted);
  }

  /**
   * Calls the sound check. `false`: the engine has answered, and no sound has got through in its
   * time. `null`: nobody can say, because the engine has not answered, and the first call shows it.
   */
  function checkSound(): Promise<boolean | null> {
    const call = begin("out", SOUND_CHECK, null);
    call.isCheck = true;
    return new Promise((resolve) => {
      const stop = world.later(() => settle(), SOUND_WITHIN);
      function settle(): void {
        if (call.told === null) return;
        call.told = null;
        stop();
        resolve(call.hadSound ? true : call.wasAnswered ? false : null);
        if (call.state === "talking") {
          leave(call, "ended");
          return;
        }
        // It is taken back as soon as the engine has said anything to it.
        call.isTakenBack = true;
        if (call.isHeard && call.invite !== null) takeBack(call, call.invite);
        finish(call, "hung_up");
      }
      call.told = settle;
      void dial(call, SOUND_CHECK);
    });
  }

  /** Says whether the person wants to be rung. The connection itself counts as being there. */
  async function register(isHere: boolean): Promise<void> {
    const used = socket;
    if (ticket === null || used === null) return;
    registration.sequence += 1;
    const who = `<sip:${ticket.device}@${OFFICE}>`;
    const request: Message = {
      method: "REGISTER",
      uri: `sip:${OFFICE}`,
      headers: [
        ["Via", via()],
        ["Max-Forwards", "70"],
        ["From", `${who};tag=${registration.tag}`],
        ["To", who],
        ["Call-ID", registration.callId],
        ["CSeq", `${registration.sequence} REGISTER`],
        ["Contact", `<${contact()}>`],
        ["Expires", isHere ? "3600" : "0"],
        ["User-Agent", AGENT],
      ],
      body: "",
    };
    let reply: Message;
    try {
      reply = await ask(request);
    } catch {
      // Without the connection, what follows from that is under way. With it, nobody answers there.
      if (socket === used) giveUp();
      return;
    }
    if (socket !== used) return;
    if (reply.code !== 200) return giveUp();
    if (!isRegistered) {
      isRegistered = true;
      world.later(() => {
        if (socket === used) tries = 0;
      }, STEADY_AFTER);
    }
    unopened = 0;
    if (isHere && isWanted) become("ready");
    // A call that has lived through the change may need a new way for its sound as well.
    for (const call of live()) if (isCut(call)) void refresh(call);
    // And one that ended here meanwhile is still up for the engine.
    for (const call of [...unsaid.keys()]) part(call);
  }

  const via = () => `SIP/2.0/WSS ${host};branch=${COOKIE}${world.random()}`;
  const contact = () => `sip:${ticket?.device ?? "page"}@${host};transport=ws`;

  function send(message: Message): void {
    if (socket === null || !isOpen) throw new Error("There is no connection to the phone system.");
    socket.send(write(message));
  }

  /** Sends a reply, if there is still a way. */
  function say(message: Message): void {
    try {
      send(message);
    } catch {
      // Whoever asked hears nothing, and gives up by itself.
    }
  }

  /** Sends a request and waits for its last reply. What comes before that goes to `early`. */
  function ask(
    request: Message,
    early?: (reply: Message) => void,
    patience = request.method === "INVITE" ? PATIENCE_CALL : PATIENCE,
  ): Promise<Message> {
    return new Promise((resolve, reject) => {
      const key = `${branchOf(request)} ${request.method}`;
      const stop = world.later(() => {
        settle();
        reject(new Error("The phone system did not answer."));
      }, patience);
      function settle(): void {
        stop();
        waiting.delete(key);
        // Whoever waited goes first: it may have something more to say on this connection.
        void Promise.resolve().then(leaveIfDone);
      }
      waiting.set(key, {
        reply(reply) {
          if ((reply.code ?? 0) < 200) return early?.(reply);
          settle();
          resolve(reply);
        },
        fail(error) {
          settle();
          reject(error);
        },
      });
      try {
        send(request);
      } catch (error) {
        settle();
        reject(error);
      }
    });
  }

  function receive(text: string): void {
    const message = parse(text);
    if (message === null) return;
    const call = calls.find((call) => call.callId === header(message, "Call-ID"));
    if (message.code === undefined) asked(message, call);
    else replied(message, message.code, call);
  }

  /** A reply to something that we have asked. */
  function replied(reply: Message, code: number, call: Live | undefined): void {
    const sequence = sequenceOf(reply);
    const one = waiting.get(`${branchOf(reply)} ${sequence?.method}`);
    if (one !== undefined) {
      one.reply(reply);
      return;
    }
    // An answer to a call is said again until its `ACK` has come (RFC 3261, 13.3.1.4).
    const isAnswer = sequence?.method === "INVITE" && code >= 200 && code < 300;
    if (sequence && isAnswer && call !== undefined && call.invite === null) {
      say(inCall(call, "ACK", [], "", sequence.number));
    }
  }

  /** Something that the engine asks of us. */
  function asked(request: Message, call: Live | undefined): void {
    const isInCall = tagOf(header(request, "To") ?? "") !== undefined;
    const isKnown = call !== undefined && call.state !== "ended";
    switch (request.method) {
      case "INVITE":
        // The same call a second time is no new call.
        if (!isInCall && call === undefined) rings(request);
        else if (isInCall && isKnown) void theyChange(call, request);
        else if (isInCall) refuse(request, 481);
        return;
      case "ACK":
        if (call?.awaitsAnswer && request.body !== "") {
          call.awaitsAnswer = false;
          void call.peer?.setRemoteDescription({ type: "answer", sdp: request.body });
        }
        return;
      case "CANCEL":
        takenBack(request);
        return;
      case "BYE":
        if (call === undefined) {
          refuse(request, 481);
          return;
        }
        say(replyTo(request, 200, "OK", null));
        finish(call, call.isTransferred ? "transferred" : "ended");
        return;
      case "OPTIONS":
      case "NOTIFY": {
        // Inside a call it is the question whether we still know it.
        if (isInCall && !isKnown) {
          refuse(request, 481);
          return;
        }
        // How a call fares that we have given away (RFC 3515, 2.4.5). One that did not get there
        // stays ours, or comes back as a new call.
        const fared = /^SIP\/2\.0 ([3-6][0-9]{2})/.exec(request.body);
        if (request.method === "NOTIFY" && fared && call !== undefined) {
          call.isTransferred = false;
          // The one that was to go with it ends like any other call from now on.
          if (call.joins !== null) call.joins.isTransferred = false;
          call.joins = null;
        }
        say(replyTo(request, 200, "OK", null, [["Allow", ALLOW]]));
        return;
      }
      default:
        say(replyTo(request, 405, "Method Not Allowed", null, [["Allow", ALLOW]]));
    }
  }

  function refuse(request: Message, code: number): void {
    const reasons: Record<number, string> = {
      480: "Temporarily Unavailable",
      481: "Call/Transaction Does Not Exist",
      486: "Busy Here",
      487: "Request Terminated",
      488: "Not Acceptable Here",
      491: "Request Pending",
      500: "Server Internal Error",
    };
    say(replyTo(request, code, reasons[code] ?? "No", world.random()));
  }

  // --- Calls ---

  function begin(direction: "in" | "out", number: string, name: string | null): Live {
    const call: Live = {
      id: world.random(),
      record: null,
      direction,
      number,
      name,
      state: direction === "in" ? "ringing" : "calling",
      muted: false,
      why: null,
      callId: "",
      ours: "",
      theirs: "",
      target: "",
      sequence: 0,
      invite: null,
      isHeard: false,
      isTakenBack: false,
      isCancelSent: false,
      peer: null,
      track: null,
      player: null,
      isChanging: false,
      awaitsAnswer: false,
      hadSound: false,
      isTransferred: false,
      joins: null,
      isCheck: false,
      wasAnswered: false,
      told: null,
    };
    calls.push(call);
    return call;
  }

  function finish(call: Live, why: End): void {
    if (call.state === "ended") return;
    call.state = "ended";
    call.why = why;
    call.invite = null;
    call.peer?.close();
    call.peer = null;
    call.track?.stop();
    call.track = null;
    if (call.player) call.player.srcObject = null;
    call.player = null;
    call.told?.();
    release();
    changed();
    world.later(() => {
      calls.splice(calls.indexOf(call), 1);
      changed();
      leaveIfDone();
    }, SHOWN_AFTER_END);
    leaveIfDone();
  }

  /** Somebody has stopped the phone, its last call is over, and nothing waits for a reply. */
  function leaveIfDone(): void {
    if (needsConnection() || waiting.size > 0 || socket === null) return;
    const open = socket;
    socket = null;
    isOpen = false;
    isRegistered = false;
    lookNoMore();
    open.close(LEFT);
  }

  /**
   * One microphone, one conversation. A call carries the room only while it is the one in which the
   * person talks, and one that waits is not heard either, whatever the phone system has said to its
   * hold. The sound check never carries the room.
   */
  function sounds(call: Live): void {
    const isSpoken = call.state === "talking" && !call.isCheck;
    if (call.track) call.track.enabled = isSpoken && !call.muted;
    if (call.player) call.player.muted = call.state === "held";
  }

  /** The other calls in which the person talks now. */
  function spoken(but: Live): Live[] {
    return live().filter((call) => call !== but && !call.isCheck && call.state === "talking");
  }

  /** Whatever else is up waits from now on, because this call gets the microphone. */
  function holdOthers(call: Live): void {
    const others = spoken(call);
    for (const other of others) {
      // At once, and not only when the phone system has agreed.
      other.state = "held";
      sounds(other);
      void tellOfHold(other);
    }
    if (others.length > 0) changed();
  }

  /** The phone system plays its music to a call that waits. If it refuses, only the music is missing. */
  async function tellOfHold(call: Live): Promise<void> {
    try {
      await weChange(call, { direction: "sendonly" });
    } catch {
      // It waits all the same: nothing of the room goes there, and it is not heard.
    }
  }

  /**
   * A call that is answered is the one in which the person talks. If they have gone back to
   * another one meanwhile, it waits, as they chose last.
   */
  function comesUp(call: Live): void {
    call.state = !call.isCheck && spoken(call).length > 0 ? "held" : "talking";
    sounds(call);
  }

  /** The sound of one call: our microphone goes there, and what comes is played. */
  function soundOf(call: Live): RTCPeerConnection {
    const peer = world.peer();
    call.peer = peer;
    const source = microphone?.getAudioTracks()[0];
    if (source && microphone) {
      // One of its own, so that one call can be muted and another one not.
      call.track = source.clone();
      sounds(call);
      peer.addTrack(call.track, microphone);
    }
    try {
      const place = ({ mimeType }: RTCRtpCodec) => CARRIED.indexOf(mimeType.toLowerCase());
      const all = world.codecs().filter((codec) => place(codec) >= 0 && codec.clockRate === 8000);
      const known = all.sort((one, other) => place(one) - place(other));
      // The browser offers what the engine does not carry as well, and that only makes it longer.
      if (known.length > 0) peer.getTransceivers()[0]?.setCodecPreferences(known);
    } catch {
      // Then the engine picks what it knows from all of it.
    }
    peer.ontrack = (event) => {
      // Nobody has to hear the tone of the sound check.
      if (call.isCheck) return;
      const player = call.player ?? world.player();
      call.player = player;
      player.autoplay = true;
      player.srcObject = event.streams[0] ?? new MediaStream([event.track]);
      sounds(call);
      void sinkOf(player, chosen.speaker);
      play(player);
    };
    peer.onconnectionstatechange = () => {
      if (call.peer !== peer) return;
      if (peer.connectionState === "connected") {
        call.hadSound = true;
        hasSound = true;
        call.told?.();
      }
      if (peer.connectionState === "failed") noSound(call);
    };
    peer.oniceconnectionstatechange = () => {
      if (call.peer !== peer || peer.iceConnectionState !== "disconnected") return;
      // The network may be another one now. A short gap mends itself.
      world.later(() => {
        if (isCut(call)) void refresh(call);
      }, NEW_WAY_AFTER);
    };
    return peer;
  }

  /** Whether the sound of a call that is up has lost its way. */
  function isCut(call: Live): boolean {
    const state = call.peer?.iceConnectionState;
    const isUp = call.state === "talking" || call.state === "held";
    return isUp && (state === "disconnected" || state === "failed");
  }

  /** Looks for a new way for the sound of a call. */
  async function refresh(call: Live, isFirst = true): Promise<void> {
    try {
      await weChange(call, {});
    } catch (error) {
      // It goes on as it is. If no sound comes back, it ends by itself. Only when both sides have
      // asked at once does ours go once more, if the sound is still gone by then.
      if (!isFirst || !(error instanceof Refused) || error.code !== 491) return;
      world.later(() => {
        if (!isOver(call) && isCut(call)) void refresh(call, false);
      }, AGAIN_AFTER[call.direction]);
    }
  }

  /** A call that is answered and never gets any sound is over. */
  function watch(call: Live): void {
    const peer = call.peer;
    world.later(() => {
      if (peer !== null && call.peer === peer && !call.hadSound) noSound(call);
    }, NO_SOUND_AFTER);
  }

  function play(player: HTMLAudioElement): void {
    const playing = player.play();
    playing?.then(
      () => {
        if (!needsClick) return;
        needsClick = false;
        changed();
      },
      (error: unknown) => {
        if (!(error instanceof Error) || error.name !== "NotAllowedError" || needsClick) return;
        needsClick = true;
        changed();
      },
    );
  }

  async function sinkOf(player: HTMLAudioElement, id: string | undefined): Promise<void> {
    if (id === undefined || typeof player.setSinkId !== "function") return;
    try {
      await player.setSinkId(id);
    } catch {
      // It plays where the browser plays everything else.
    }
  }

  /** No sound gets through. If it never did, the network blocks it, and other phones should ring. */
  function noSound(call: Live): void {
    // On this network sound has got through: in the check, or in a call that is still here.
    const works = hasSound || calls.some((other) => other !== call && other.hadSound);
    const never = !call.hadSound && !works;
    leave(call, "no_sound");
    // Whoever made the sound check says what follows from it.
    if (!never || !isWanted || call.isCheck) return;
    isWanted = false;
    void register(false);
    become("network_blocked");
    leaveIfDone();
  }

  /** It rings while a call waits for this page. */
  function ring(): void {
    if (options.ringtone === undefined) return;
    const isRinging = calls.some((call) => call.direction === "in" && call.state === "ringing");
    if (isRinging && ringer === null) {
      ringer = world.player();
      ringer.src = options.ringtone;
      ringer.loop = true;
      void sinkOf(ringer, chosen.ringer ?? chosen.speaker);
      play(ringer);
    } else if (!isRinging && ringer !== null) {
      ringer.pause();
      ringer = null;
    }
  }

  /** A request of ours in a call that both know. */
  function inCall(
    call: Live,
    method: string,
    more: [string, string][] = [],
    body = "",
    /** Of the request that an `ACK` belongs to. */
    sequence?: number,
  ): Message {
    if (method !== "ACK") call.sequence += 1;
    return {
      method,
      uri: call.target,
      headers: [
        ["Via", via()],
        ["Max-Forwards", "70"],
        ["From", call.ours],
        ["To", call.theirs],
        ["Call-ID", call.callId],
        ["CSeq", `${sequence ?? call.sequence} ${method}`],
        ["Contact", `<${contact()}>`],
        ["User-Agent", AGENT],
        ...more,
      ],
      body,
    };
  }

  const SDP: [string, string] = ["Content-Type", "application/sdp"];

  async function dial(call: Live, number: string): Promise<void> {
    if (ticket === null) return finish(call, "failed");
    const who = `<sip:${ticket.device}@${OFFICE}>`;
    call.callId = world.random() + world.random();
    call.ours = `${who};tag=${world.random()}`;
    call.theirs = `<${addressFor(number)}>`;
    call.target = addressFor(number);
    let invite: Message | null = null;
    try {
      const peer = soundOf(call);
      await peer.setLocalDescription(await peer.createOffer());
      // The person may have given it up before anything was sent.
      if (call.state === "ended") return;
      invite = inCall(call, "INVITE", [["Allow", ALLOW], SDP], described(peer));
      call.invite = invite;
      const sent = invite;
      const reply = await ask(sent, (early) => hears(call, sent, early));
      await answered(call, sent, reply);
    } catch {
      // Nobody waits for its reply any more, so the engine must not go on ringing anybody.
      if (invite !== null && call.isHeard && isOpen) takeBack(call, invite);
      finish(call, "failed");
    }
  }

  function described(peer: RTCPeerConnection): string {
    return peer.localDescription?.sdp ?? "";
  }

  /** The engine says something before anybody has answered. */
  function hears(call: Live, invite: Message, early: Message): void {
    call.isHeard = true;
    call.record = header(early, "X-Rusterisk-Call") ?? call.record;
    if (call.isTakenBack) takeBack(call, invite);
    if (call.state === "ended" || early.code === 100) return;
    call.state = "ringing";
    // Some of what is said before the answer can be heard, such as the tone of another country.
    if (early.body !== "" && call.peer?.signalingState === "have-local-offer") {
      void call.peer.setRemoteDescription({ type: "pranswer", sdp: early.body }).catch(() => {});
    }
    changed();
  }

  /** Takes back a call of ours that nobody has answered yet. Its own last reply says how it ended. */
  function takeBack(call: Live, invite: Message): void {
    if (call.isCancelSent) return;
    call.isCancelSent = true;
    const kept = invite.headers.filter(([name]) =>
      ["via", "max-forwards", "from", "to", "call-id"].includes(name.toLowerCase()),
    );
    const sequence = sequenceOf(invite)?.number ?? call.sequence;
    const cancel: Message = {
      method: "CANCEL",
      uri: invite.uri ?? call.target,
      headers: [...kept, ["CSeq", `${sequence} CANCEL`]],
      body: "",
    };
    ask(cancel).catch(() => {});
  }

  /** The last reply to a call of ours. */
  async function answered(call: Live, invite: Message, reply: Message): Promise<void> {
    const code = reply.code ?? 500;
    const sequence = sequenceOf(invite)?.number ?? call.sequence;
    call.invite = null;
    call.record = header(reply, "X-Rusterisk-Call") ?? call.record;
    call.theirs = header(reply, "To") ?? call.theirs;
    if (code >= 300) {
      // It belongs to the same exchange as the request (RFC 3261, 17.1.1.3).
      const kept = invite.headers.filter(([name]) =>
        ["via", "max-forwards", "from", "call-id"].includes(name.toLowerCase()),
      );
      const ack: Message = {
        method: "ACK",
        uri: invite.uri ?? call.target,
        headers: [...kept, ["To", call.theirs], ["CSeq", `${sequence} ACK`]],
        body: "",
      };
      say(ack);
      return finish(call, whyRefused(reply));
    }
    const theirs = header(reply, "Contact");
    if (theirs !== undefined) call.target = addressOf(theirs);
    say(inCall(call, "ACK", [], "", sequence));
    if (call.state === "ended") {
      // It was answered in the moment in which the person gave it up.
      ask(inCall(call, "BYE")).catch(() => {});
      return;
    }
    // From here on both know the call, so whoever gives it up now has to say goodbye.
    comesUp(call);
    call.wasAnswered = true;
    watch(call);
    changed();
    try {
      await call.peer?.setRemoteDescription({ type: "answer", sdp: reply.body });
    } catch {
      leave(call, "failed");
      return;
    }
    if (call.state === "held") void tellOfHold(call);
  }

  function whyRefused(reply: Message): End {
    const why = header(reply, "X-Rusterisk-Why");
    if (why === "limit" || why === "not_open") return why;
    switch (reply.code) {
      case 486:
      case 600:
        return "busy";
      case 408:
      case 480:
        return "no_answer";
      case 404:
      case 484:
        return "not_found";
      case 403:
      case 603:
        return "refused";
      default:
        return "failed";
    }
  }

  /** Ends a call that both know. */
  function leave(call: Live, why: End): void {
    if (call.state === "ended") return;
    part(call);
    finish(call, why);
  }

  /**
   * Tells the engine that a call is over. Without a way to say so, the engine hears it on the
   * next connection: the call has a connection again then, and would stay up for the other side.
   */
  function part(call: Live): void {
    const owe = (): void => {
      if (socket !== null && isOpen) forget(call);
      else if (!unsaid.has(call))
        unsaid.set(
          call,
          world.later(() => forget(call), UNSAID_FOR),
        );
    };
    if (socket === null || !isOpen) {
      owe();
      return;
    }
    // A reply of any kind settles it, and so does an engine that is there and says nothing.
    ask(inCall(call, "BYE")).then(() => forget(call), owe);
  }

  function forget(call: Live): void {
    unsaid.get(call)?.();
    if (unsaid.delete(call)) leaveIfDone();
  }

  /** Somebody calls this page. */
  function rings(invite: Message): void {
    const isBusy = live().length >= MOST_CALLS;
    if (!isWanted || status !== "ready" || isBusy) {
      refuse(invite, isBusy ? 486 : 480);
      return;
    }
    const from = header(invite, "From") ?? "";
    const caller = addressOf(from);
    const call = isHidden(caller)
      ? begin("in", "", null)
      : begin("in", userOf(caller), nameOf(from));
    call.callId = header(invite, "Call-ID") ?? "";
    call.theirs = from;
    call.ours = `${header(invite, "To") ?? ""};tag=${world.random()}`;
    call.target = addressOf(header(invite, "Contact") ?? from);
    call.record = header(invite, "X-Rusterisk-Call") ?? null;
    call.invite = invite;
    say(ringing(call, invite, 180, "Ringing"));
    changed();
  }

  /** A reply to their request that began the call, with our tag. */
  function ringing(call: Live, invite: Message, code: number, reason: string, body = ""): Message {
    const reply = replyTo(invite, code, reason, null, [], body);
    reply.headers = reply.headers.map(([name, value]) =>
      name.toLowerCase() === "to" || name.toLowerCase() === "t" ? [name, call.ours] : [name, value],
    );
    reply.headers.push(["Contact", `<${contact()}>`], ["Allow", ALLOW], ["User-Agent", AGENT]);
    if (body !== "") reply.headers.push(SDP);
    return reply;
  }

  async function pickUp(call: Live): Promise<void> {
    const invite = call.invite;
    if (invite === null || call.isChanging) return;
    call.isChanging = true;
    try {
      const peer = soundOf(call);
      if (invite.body === "") {
        // They want our offer, and answer it with their `ACK`.
        await peer.setLocalDescription(await peer.createOffer());
        call.awaitsAnswer = true;
      } else {
        await peer.setRemoteDescription({ type: "offer", sdp: invite.body });
        await peer.setLocalDescription(await peer.createAnswer());
      }
      // Whoever called may have given up meanwhile.
      if (call.invite !== invite) return;
      send(ringing(call, invite, 200, "OK", described(peer)));
      call.invite = null;
      // If it waits, the phone system is not told, because its `ACK` is still to come: the caller
      // hears nothing until the person takes the call.
      comesUp(call);
      watch(call);
      changed();
    } catch {
      if (call.invite === invite) say(ringing(call, invite, 488, "Not Acceptable Here"));
      finish(call, "failed");
    } finally {
      call.isChanging = false;
    }
  }

  /** Whoever called has given up, or another phone has the call. */
  function takenBack(cancel: Message): void {
    const branch = branchOf(cancel);
    const call = calls.find((call) => call.invite !== null && branchOf(call.invite) === branch);
    if (call === undefined || call.direction !== "in" || call.invite === null) {
      refuse(cancel, 481);
      return;
    }
    say(replyTo(cancel, 200, "OK", null));
    say(ringing(call, call.invite, 487, "Request Terminated"));
    const isElsewhere = /cause=200/.test(header(cancel, "Reason") ?? "");
    finish(call, isElsewhere ? "elsewhere" : "missed");
  }

  /** The engine wants something else for the sound of a call. */
  async function theyChange(call: Live, invite: Message): Promise<void> {
    const peer = call.peer;
    if (peer === null) return refuse(invite, 488);
    if (call.isChanging) return refuse(invite, 491);
    call.isChanging = true;
    try {
      if (invite.body === "") {
        await peer.setLocalDescription(await peer.createOffer());
        call.awaitsAnswer = true;
      } else {
        await peer.setRemoteDescription({ type: "offer", sdp: invite.body });
        await peer.setLocalDescription(await peer.createAnswer());
      }
      send(ringing(call, invite, 200, "OK", described(peer)));
    } catch {
      // As it was, or the browser would wait for the end of this change at the next one.
      const back = { type: "rollback" } as const;
      if (peer.signalingState === "have-remote-offer") {
        await peer.setRemoteDescription(back).catch(() => {});
      } else if (peer.signalingState === "have-local-offer") {
        await peer.setLocalDescription(back).catch(() => {});
      }
      say(ringing(call, invite, 488, "Not Acceptable Here"));
    } finally {
      call.isChanging = false;
    }
  }

  /** We want something else for the sound of a call: to hold it, or a new way for it. */
  async function weChange(
    call: Live,
    { direction }: { direction?: RTCRtpTransceiverDirection },
  ): Promise<void> {
    const peer = call.peer;
    const sound = peer?.getTransceivers()[0];
    if (!peer || !sound) throw new Error("This call has no sound.");
    if (call.isChanging) throw new Error("Something else about this call is being changed.");
    call.isChanging = true;
    const before = sound.direction;
    try {
      if (direction !== undefined) sound.direction = direction;
      const offer = await peer.createOffer({ iceRestart: direction === undefined });
      await peer.setLocalDescription(offer);
      const invite = inCall(call, "INVITE", [["Allow", ALLOW], SDP], described(peer));
      // The engine answers this by itself, so it does not wait as long as for a person.
      const reply = await ask(invite, undefined, PATIENCE);
      const sequence = sequenceOf(invite)?.number ?? call.sequence;
      if (reply.code !== 200) {
        // This `ACK` belongs to the exchange of the request that was refused.
        const ack: Message = {
          method: "ACK",
          uri: call.target,
          headers: [
            ["Via", header(invite, "Via") ?? via()],
            ["Max-Forwards", "70"],
            ["From", call.ours],
            ["To", header(reply, "To") ?? call.theirs],
            ["Call-ID", call.callId],
            ["CSeq", `${sequence} ACK`],
          ],
          body: "",
        };
        say(ack);
        throw new Refused(reply.code);
      }
      say(inCall(call, "ACK", [], "", sequence));
      await peer.setRemoteDescription({ type: "answer", sdp: reply.body });
    } catch (error) {
      // As it was, so that the next offer says what is true.
      sound.direction = before;
      if (peer.signalingState === "have-local-offer") {
        await peer.setLocalDescription({ type: "rollback" }).catch(() => {});
      }
      throw error;
    } finally {
      call.isChanging = false;
    }
  }

  async function refer(call: Live, to: string): Promise<void> {
    const reply = await ask(inCall(call, "REFER", [["Refer-To", `<${to}>`]]));
    if (reply.code !== 202 && reply.code !== 200) throw new Refused(reply.code);
    // The engine ends this call itself as soon as the other one stands.
    call.isTransferred = true;
  }

  function need(id: string): Live {
    const call = found(id);
    if (call === undefined) throw new Error("There is no such call.");
    return call;
  }

  // --- What the page sees ---

  world.onLeave(() => {
    const open = socket;
    socket = null;
    open?.close(LEFT);
  });
  world.onOnline(() => {
    // It may be another network, and that one is not known yet.
    hasSound = false;
    if (isWanted && socket === null) void connect();
    else void look();
  });
  world.onShown(() => {
    // The machine may have slept, and the connection with it.
    if (socket !== null) void look();
    else if (isWanted) void connect();
  });

  const phone: Phone = {
    get state() {
      return state;
    },

    onChange(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },

    async start() {
      if (microphone === null || hasEnded(microphone)) {
        let opened: MediaStream;
        try {
          opening ??= openMicrophone(chosen.microphone ?? null).catch((error: unknown) => {
            // The one that was chosen is not there any more, such as a headset that is not plugged
            // in today. The phone forgets it and takes the one that the browser gives.
            if (chosen.microphone === undefined) throw error;
            return openMicrophone(null).then((opened) => {
              choose(undefined);
              return opened;
            });
          });
          opened = await opening;
        } catch {
          become("no_microphone");
          return;
        } finally {
          opening = null;
        }
        if (microphone !== null && microphone !== opened && !hasEnded(microphone)) {
          // Another one was chosen meanwhile. The calls have that one, so it stays.
          for (const track of opened.getTracks()) track.stop();
        } else {
          const last = microphone;
          microphone = opened;
          if (last !== null && last !== opened) for (const track of last.getTracks()) track.stop();
          // A call that was up when the microphone went is heard again.
          if (live().length > 0) await carryOver(opened);
          // It has gone meanwhile, or the last call has ended and has given it back.
          if (microphone !== opened) return phone.start();
        }
      }
      isWanted = true;
      tries = 0;
      unopened = 0;
      // In a click, the browser lets everything play that waited for one.
      for (const { player } of calls) if (player) play(player);
      if (ringer) play(ringer);
      if (status === "ready") return;
      if (socket !== null && isOpen) {
        become("connecting");
        await comeIn();
      } else {
        await connect();
      }
      if (status !== "connecting") return;
      await new Promise<void>((resolve) => {
        const stop = phone.onChange(({ status }) => {
          if (status === "connecting") return;
          stop();
          resolve();
        });
      });
    },

    stop() {
      isWanted = false;
      if (socket !== null && isOpen) void register(false);
      become("away");
    },

    call(number) {
      const wanted = dialled(number);
      if (wanted === null) throw new Error("This is not a number that can be dialled.");
      if (isEmergency(wanted)) return { type: "emergency" };
      if (!isRegistered || microphone === null) throw new Error("The phone is not connected.");
      if (live().length >= MOST_CALLS) throw new Error("There are too many calls at once.");
      const call = begin("out", wanted, null);
      holdOthers(call);
      changed();
      void dial(call, wanted);
      return { type: "call", id: call.id };
    },

    answer(id) {
      const call = need(id);
      if (call.direction !== "in" || call.state !== "ringing") return;
      holdOthers(call);
      void pickUp(call);
    },

    hangUp(id) {
      const call = found(id);
      if (call === undefined) return;
      if (call.state === "talking" || call.state === "held") return leave(call, "hung_up");
      if (call.direction === "in") {
        if (call.invite !== null) say(ringing(call, call.invite, 486, "Busy Here"));
        return finish(call, "hung_up");
      }
      // For the person it is over. A request that the engine has not said anything to cannot be
      // taken back yet (RFC 3261, 9.1), so that follows with its first reply.
      call.isTakenBack = true;
      if (call.isHeard && call.invite !== null) takeBack(call, call.invite);
      finish(call, "hung_up");
    },

    mute(id, on) {
      const call = need(id);
      call.muted = on;
      sounds(call);
      changed();
    },

    async hold(id, on) {
      const call = need(id);
      if (call.invite !== null || (call.state === "held") === on) return;
      await weChange(call, { direction: on ? "sendonly" : "sendrecv" });
      if (call.state === "ended") return;
      // Nothing of the room goes out while it waits, and whoever is taken back gets the microphone.
      call.state = on ? "held" : "talking";
      if (!on) holdOthers(call);
      sounds(call);
      changed();
    },

    keypad(id, digits) {
      const call = need(id);
      if (!/^[0-9*#A-D]+$/.test(digits)) throw new Error("These are not keys of a phone.");
      const keys = call.peer?.getSenders().find((sender) => sender.dtmf)?.dtmf;
      try {
        if (!keys) throw new Error("It has no sound.");
        keys.insertDTMF(digits, 100, 70);
      } catch {
        // Such as a call that is not answered yet, or one whose sound has gone.
        throw new Error("This call cannot send keys now.");
      }
    },

    async transfer(id, to) {
      const call = need(id);
      const number = dialled(to);
      if (number === null) throw new Error("This is not a number that can be dialled.");
      if (isEmergency(number)) throw new Error("A call cannot be given to an emergency number.");
      await refer(call, addressFor(number));
    },

    async transferTo(id, other) {
      let [call, second] = [need(id), need(other)];
      if (call === second) throw new Error("These are the same call.");
      // The engine wants the number of the one who stays, so a hidden one is the one who is told.
      if (second.number === "") [call, second] = [second, call];
      if (second.number === "") throw new Error("Both callers hide their numbers.");
      const theirs = tagOf(second.theirs) ?? "";
      const ours = tagOf(second.ours) ?? "";
      const names = `${second.callId};to-tag=${theirs};from-tag=${ours}`;
      const to = `${addressFor(second.number)}?Replaces=${encodeURIComponent(names)}`;
      await refer(call, to);
      second.isTransferred = true;
      call.joins = second;
    },

    get chosen() {
      return { ...chosen };
    },

    async devices() {
      const all = await world.devices();
      const named = (kind: MediaDeviceKind) =>
        all
          .filter((device) => device.kind === kind)
          .map(({ deviceId, label }) => ({ id: deviceId, label }));
      return { microphones: named("audioinput"), speakers: named("audiooutput") };
    },

    async use(devices) {
      const before = chosen.microphone;
      chosen = { ...chosen, ...devices };
      if (devices.speaker !== undefined) {
        for (const { player } of calls) if (player) await sinkOf(player, devices.speaker);
      }
      if (ringer && (devices.ringer ?? devices.speaker) !== undefined) {
        await sinkOf(ringer, chosen.ringer ?? chosen.speaker);
      }
      if (devices.microphone === undefined) return;
      // With no microphone open and no call up, `start()` opens the one that was chosen.
      if (microphone === null && live().length === 0) return;
      const next = await openMicrophone(devices.microphone).catch((error: unknown) => {
        // The phone stays with the one that works.
        if (chosen.microphone === devices.microphone) choose(before);
        throw error;
      });
      if (chosen.microphone !== devices.microphone) {
        // Another one was chosen while this one opened. The choice that came last wins.
        for (const track of next.getTracks()) track.stop();
        return;
      }
      await carryOver(next);
      // What was there goes.
      const last = microphone;
      microphone = next;
      if (last !== null && last !== next) for (const track of last.getTracks()) track.stop();
      // It may have gone while the calls changed over, and nobody was told.
      if (hasEnded(next)) gone(next);
      // It may be needed by nobody any more by now.
      release();
    },
  };
  return phone;
}
