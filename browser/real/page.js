// The page of the other system, as its people see it: a button, and what their phone says. The
// test in phone.mjs serves it, and reads `phone` and `peers` from the window.
import { createPhone } from "/phone/index.js";

// Only for the test, which wants to know what arrives: every connection for sound of this page.
const peers = [];
const Peer = window.RTCPeerConnection;
window.RTCPeerConnection = class extends Peer {
  constructor(...options) {
    super(...options);
    peers.push(this);
    // Whether its sound has ever had a way, which nobody can ask once it is closed.
    this.addEventListener("connectionstatechange", () => {
      if (this.connectionState === "connected") this.hadWay = true;
    });
  }
};

// A real system knows from its own session who this is. Here the address of the page says it.
const person = new URLSearchParams(location.search).get("as") ?? "";
const phone = createPhone({
  ticket: async () => {
    const answer = await fetch(`/ticket?as=${encodeURIComponent(person)}`, { method: "POST" });
    if (!answer.ok) throw new Error(`no ticket: ${answer.status}`);
    return answer.json();
  },
});

const shown = document.querySelector("#state");
phone.onChange((state) => {
  shown.textContent = JSON.stringify(state, null, 2);
});
document.querySelector("#start").addEventListener("click", () => {
  phone.start().catch((error) => {
    shown.textContent = String(error);
  });
});
Object.assign(window, { phone, peers });
