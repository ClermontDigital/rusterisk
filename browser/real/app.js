// A mobile app, as far as the phone system sees one: JsSIP with the settings that an SDK for mobile
// apps gives it, in a page, because Chrome has what a mobile phone has for sound. The test in
// phone.mjs builds this file with JsSIP into one script, serves it, and reads `phone` and `peers`
// from the window.
import { UA } from "jssip";

// Only for the test, which wants to know what arrives: every connection for sound of this page.
const peers = [];
const Peer = window.RTCPeerConnection;
window.RTCPeerConnection = class extends Peer {
  constructor(...options) {
    super(...options);
    peers.push(this);
  }
};

/**
 * The connection that JsSIP uses. An app shows its key when it opens the connection, in a header,
 * and no page in a browser can send that header. So this one goes to the test, which opens the
 * real connection with the key and passes everything on. JsSIP hears the address of the real one,
 * as in an app.
 */
class Line {
  constructor(url, through) {
    const [, scheme = "wss", host = ""] = /^(wss?):\/\/([^/?#]+)/i.exec(url) ?? [];
    this.url = url;
    this.sip_uri = `sip:${host};transport=ws`;
    this.via_transport = scheme.toUpperCase();
    this.through = through;
    this.socket = null;
    this.onconnect = () => {};
    this.ondisconnect = () => {};
    this.ondata = () => {};
  }

  connect() {
    if (this.isConnected() || this.isConnecting()) return;
    this.disconnect();
    const socket = new WebSocket(this.through, "sip");
    this.socket = socket;
    socket.binaryType = "arraybuffer";
    socket.onopen = () => {
      if (this.socket === socket) this.onconnect();
    };
    socket.onmessage = (event) => {
      if (this.socket === socket) this.ondata(event.data);
    };
    socket.onclose = (event) => {
      if (this.socket !== socket) return;
      this.socket = null;
      this.ondisconnect(event.wasClean !== true, event.code, event.reason);
    };
  }

  disconnect() {
    const socket = this.socket;
    if (!socket) return;
    this.socket = null;
    socket.onopen = null;
    socket.onmessage = null;
    socket.onclose = null;
    socket.close();
  }

  send(message) {
    if (!this.socket || !this.isConnected()) return false;
    this.socket.send(message);
    return true;
  }

  isConnected() {
    return this.socket?.readyState === 1;
  }

  isConnecting() {
    return this.socket?.readyState === 0;
  }
}

/** What the test reads: as the phone of a page says it, as far as an app has the same. */
const state = { status: "new", calls: [] };
const sessions = new Map();
const shown = document.querySelector("#state");
const sound = document.querySelector("#sound");
const show = () => {
  shown.textContent = JSON.stringify(state, null, 2);
};
const options = { mediaConstraints: { audio: true, video: false }, pcConfig: { iceServers: [] } };
let agent = null;
let office = "";

/** Keeps what happens to a call where the test finds it. */
function follow(session, direction, request) {
  const call = {
    id: String(state.calls.length + 1),
    direction,
    state: direction === "in" ? "ringing" : "calling",
    number: session.remote_identity.uri.user,
    name: session.remote_identity.display_name ?? "",
    // What a push would have had, and the name of the call in the phone system.
    wakes: request?.getHeader("X-PBX-Call-ID") ?? null,
    record: request?.getHeader("X-Rusterisk-Call") ?? null,
    why: null,
    new_ways: 0,
  };
  state.calls.push(call);
  sessions.set(call.id, session);
  const is = (now, why = null) => {
    if (call.state === "ended") return;
    call.state = now;
    call.why = why;
    show();
  };
  session.on("peerconnection", ({ peerconnection }) => {
    peerconnection.addEventListener("track", (event) => {
      sound.srcObject = event.streams[0] ?? new MediaStream([event.track]);
    });
  });
  session.on("progress", ({ originator }) => {
    if (originator === "remote") is("ringing");
  });
  session.on("confirmed", () => is("talking"));
  session.on("hold", ({ originator }) => {
    if (originator === "local") is("held");
  });
  session.on("unhold", ({ originator }) => {
    if (originator === "local") is("talking");
  });
  session.on("ended", ({ originator, cause }) => is("ended", `${originator}: ${cause}`));
  session.on("failed", ({ originator, cause }) => is("ended", `${originator}: ${cause}`));
  show();
  return call;
}

const sessionOf = (id) => {
  const session = sessions.get(id);
  if (!session) throw new Error(`There is no call ${id}.`);
  return session;
};

const phone = {
  state,

  /** With what pairing has given this phone. `through` is where the test takes the connection. */
  start({ username, password, url, through }) {
    office = /^wss?:\/\/(\[[^\]]+\]|[^:/?#]+)/i.exec(url)?.[1] ?? "";
    agent = new UA({
      sockets: new Line(url, through),
      uri: `sip:${username}@${office}`,
      authorization_user: username,
      password,
      register: true,
      register_expires: 300,
      session_timers: false,
      user_agent: "an app with JsSIP",
    });
    const says = (status) => () => {
      state.status = status;
      show();
    };
    agent.on("connected", says("connected"));
    agent.on("disconnected", says("disconnected"));
    agent.on("registered", says("registered"));
    agent.on("unregistered", says("unregistered"));
    agent.on("registrationFailed", ({ cause, response }) => {
      says(`not registered: ${response?.status_code ?? ""} ${cause}`)();
    });
    agent.on("newRTCSession", ({ originator, session, request }) => {
      if (originator === "remote") follow(session, "in", request);
    });
    agent.start();
  },

  /** What a push makes an app do. */
  register() {
    agent.register();
  },

  call(number) {
    const session = agent.call(`sip:${number}@${office}`, options);
    const call = follow(session, "out", null);
    // JsSIP has made the connection for the sound before anybody could listen for it.
    session.connection.addEventListener("track", (event) => {
      sound.srcObject = event.streams[0] ?? new MediaStream([event.track]);
    });
    return call.id;
  },

  answer(id) {
    sessionOf(id).answer(options);
  },

  /** Done once the engine has agreed. Until then JsSIP takes no other change of the call. */
  hold(id, on) {
    const session = sessionOf(id);
    return new Promise((agreed, refused) => {
      const began = on ? session.hold({}, agreed) : session.unhold({}, agreed);
      if (!began) refused(new Error("JsSIP does not change this call now."));
    });
  },

  /** After a change of network: ICE begins again, with a new offer. */
  newWay(id) {
    const call = state.calls.find((one) => one.id === id);
    const done = () => {
      call.new_ways += 1;
      show();
    };
    const began = sessionOf(id).renegotiate({ rtcOfferConstraints: { iceRestart: true } }, done);
    if (!began) throw new Error("JsSIP does not change this call now.");
  },

  hangUp(id) {
    sessionOf(id).terminate();
  },
};

document.querySelector("#start").addEventListener("click", () => {
  state.status = "started";
  show();
});
Object.assign(window, { phone, peers });
