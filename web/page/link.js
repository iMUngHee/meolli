const plain = (value) => value !== null && typeof value === "object" && !Array.isArray(value);

/** A frame has exactly one key, its kind. Anything else is dropped. */
export function single(value) {
  return plain(value) && Object.keys(value).length === 1 ? value : undefined;
}

/** meolli drops an input of any other shape without an answer, and the app would wait for one. */
export function isInput(input) {
  return (
    plain(input) &&
    typeof input.name === "string" &&
    plain(input.values) &&
    Object.values(input.values).every((value) => typeof value === "string" || Number.isSafeInteger(value)) &&
    Number.isSafeInteger(input.state) &&
    input.state >= 0
  );
}

function parse(text) {
  try {
    return single(JSON.parse(text));
  } catch {
    return undefined;
  }
}

const PATIENCE = { opening: 10_000, back: 30_000 };
const PAUSES = [300, 700, 1500, 3000];

/**
 * Keeps the page connected to its view. It enters with the ticket of the link once, and with
 * the pass that it got for it from then on.
 *
 * `on.state(state)` hears "connecting", "open", "lost" (trying again), "offline" (gave up)
 * and, for good, "unknownLink", "ended" and "replaced".
 */
export function createLink({ address, ticket, pass, needsApp, on, Socket = WebSocket }) {
  let socket;
  let spent = false;
  let state;
  let since = Date.now();
  let tries = 0;
  let timer;

  const final = () => ["unknownLink", "ended", "replaced"].includes(state);
  function become(next) {
    if (state === next || final()) return;
    state = next;
    on.state(state);
  }

  function connect() {
    clearTimeout(timer);
    become(pass ? "lost" : "connecting");
    const mine = new Socket(address);
    socket = mine;
    let told;
    mine.onmessage = ({ data }) => {
      if (socket !== mine) return;
      const frame = parse(data);
      if (!frame) return;
      if (frame.open) {
        become("open");
        tries = 0;
        on.open(frame.open);
      } else if (frame.bye) {
        told = frame.bye.reason;
      } else {
        on.frame(frame);
      }
    };
    mine.onopen = () => {
      if (socket !== mine) return;
      if (!pass) spent = true;
      mine.send(JSON.stringify({ enter: { ticket: pass ?? ticket, needsApp: needsApp() } }));
    };
    mine.onclose = () => {
      if (socket !== mine) return;
      socket = undefined;
      if (told && told !== "offline") return become(told);
      // The link works once. Without a pass nothing is left to come back with.
      if (spent && !pass && told !== "offline") return become("unknownLink");
      retry();
    };
  }

  function retry() {
    if (state === "open") since = Date.now();
    become(pass ? "lost" : "connecting");
    if (Date.now() - since > (pass ? PATIENCE.back : PATIENCE.opening)) return become("offline");
    timer = setTimeout(connect, PAUSES[Math.min(tries++, PAUSES.length - 1)]);
  }

  function again() {
    if (final()) return;
    const old = socket;
    socket = undefined;
    old?.close();
    since = Date.now();
    tries = 0;
    connect();
  }

  return {
    connect,
    /** Leaves the present connection, if there is one, and makes another. */
    again,
    /** When the page is looked at again there is no reason to wait for the next try. */
    hurry() {
      if (state === "lost" && !socket) again();
    },
    end(reason) {
      become(reason);
      clearTimeout(timer);
      const old = socket;
      socket = undefined;
      old?.close();
    },
    keep(value) {
      pass = value;
    },
    /** Says whether the frame could be sent. */
    send(frame) {
      if (state !== "open" || socket?.readyState !== 1) return false;
      socket.send(JSON.stringify(frame));
      return true;
    },
  };
}
