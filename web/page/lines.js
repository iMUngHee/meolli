/** Passes each line of a stream on once, however often the connection starts over. */
export function createLines(pass) {
  let stream;
  let next = 0;
  let over = false;
  // What came before the app was ready to listen.
  let kept = [];
  let open = false;

  function hand(message) {
    if (open) pass(message);
    else kept.push(message);
  }

  return {
    /** Returns false when lines are missing, so that the page has to ask for them again. */
    take({ stream: id, from, lines, ended }) {
      const anew = id !== stream;
      // A complete stream that comes again after a reconnection has nothing to add.
      if (!anew && over) return true;
      if (anew ? from > 0 : from > next) return false;
      if (anew) [stream, next, over, kept] = [id, 0, false, []];
      const fresh = lines.slice(next - from);
      if (!anew && !fresh.length && !ended) return true;
      hand({ from: next, lines: fresh, ended });
      next += fresh.length;
      over = ended;
      return true;
    },
    ready() {
      open = true;
      for (const message of kept.splice(0)) pass(message);
    },
    /** For an app that starts anew: it needs every line again. */
    forget() {
      [stream, next, over, kept, open] = [undefined, 0, false, [], false];
    },
  };
}
