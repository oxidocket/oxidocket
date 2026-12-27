// SPDX-License-Identifier: MPL-2.0

// What PDF.js asks a worker has to be answered, also when the worker is gone.
// Otherwise its promises stay pending for ever, and WebKit then keeps a stream
// that is being read or canceled, and with it the whole viewer. PDF.js has no
// such answers, and its messages are no public interface: answers.test.js runs
// the real one.

/** In PDF.js: how a question is answered, and what happens to a stream. */
const [DATA, FAILED] = [1, 2];
export const [CANCEL, CANCEL_COMPLETE, CLOSE, ENQUEUE, ERROR, PULL, PULL_COMPLETE, START_COMPLETE] = [1, 2, 3, 4, 5, 6, 7, 8];
/** What PDF.js takes for an end that was asked for. */
export const enough = () => Object.assign(new Error('This is enough'), { name: 'AbortException' });
/** An answer to `message`, or one that seems to come from the other side of its stream. */
export const reply = ({ sourceName, targetName }, data) => new MessageEvent('message', { data: { sourceName: targetName, targetName: sourceName, ...data } });

/**
 * A port to `worker` for PDF.js, which notes what is asked, and answers it once
 * the worker is gone. The worker cannot be the port itself: in WebKit it hears
 * nothing any more after its end, not even events of the page.
 * @param {Worker} worker
 */
export function answerFor(worker) {
  const port = Object.assign(new EventTarget(), { postMessage });
  /** What has no answer yet. A stream has up to three: for its start, for more of it, and for its end. @type {Map<string, any>} */
  const open = new Map();
  let gone = false;
  let timer;

  const nameOf = (side, { callbackId, streamId }) => `${side} ${callbackId ? 'question' : 'stream'} ${callbackId ?? streamId}`;
  function asked(message) {
    const { action, stream, callbackId, streamId, sourceName } = message ?? {};
    const name = nameOf(sourceName, message ?? {});
    if (action && (callbackId || streamId)) open.set(name, { message, start: !!streamId, more: false, canceled: false, over: false });
    const it = streamId && open.get(name);
    if (it && stream === PULL) it.more = true;
    if (it && stream === CANCEL) it.canceled = true;
  }
  function note(data) {
    const { stream, callback, targetName } = data ?? {};
    const name = nameOf(targetName, data ?? {});
    const it = open.get(name);
    if (!it) return;
    if (stream === START_COMPLETE) it.start = false;
    if (stream === PULL_COMPLETE) it.more = false;
    // A stream that was canceled waits for the answer to that, whatever else comes.
    if (stream === CANCEL_COMPLETE || (!it.canceled && (stream === CLOSE || stream === ERROR))) it.over = true;
    if (callback || (it.over && !it.start && !it.more)) open.delete(name);
  }

  function tell(data) {
    note(data);
    port.dispatchEvent(new MessageEvent('message', { data }));
  }
  function answer() {
    for (const { message, start, more, canceled, over } of [...open.values()]) {
      const { action, callbackId, streamId } = message;
      const say = (data) => tell(reply(message, data).data);
      // The document is closed only when PDF.js hears that its worker has ended.
      if (callbackId) say(action === 'Terminate' ? { callback: DATA, callbackId, data: null } : { callback: FAILED, callbackId, reason: enough() });
      else {
        if (start) say({ stream: START_COMPLETE, streamId, success: true });
        if (more) say({ stream: PULL_COMPLETE, streamId, success: true });
        if (!over) say(canceled ? { stream: CANCEL_COMPLETE, streamId, success: true } : { stream: ERROR, streamId, reason: enough() });
      }
    }
  }
  /** Not while PDF.js is asking. */
  function soon() {
    clearTimeout(timer);
    timer = setTimeout(answer);
  }

  function postMessage(message, transfer) {
    asked(message);
    if (gone) soon();
    else worker.postMessage(message, transfer);
  }
  worker.addEventListener('message', ({ data }) => gone || tell(data));
  return {
    port,
    /** How many questions and streams are open. */
    get open() {
      return open.size;
    },
    /** End the worker. What is open is answered, and what is asked from now on. */
    end() {
      gone = true;
      worker.terminate();
      soon();
    },
  };
}
