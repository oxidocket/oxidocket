// SPDX-License-Identifier: MPL-2.0

/**
 * A search as you type. While a request is under way, only the newest query
 * waits: a request that is called off keeps its search slot on the server
 * until its statement ends, so calling off the old ones would use up both
 * slots that a person has.
 */
export class Lookup {
  /** The last answer; `res` is null if it failed. @type {{ query: string, res: any } | null} */
  #last = $state.raw(null);
  /** @type {string | null} */ #next = null;
  #busy = false;
  #run;
  /** Counts resets: an answer from before is dropped, and not waited for. */
  #turn = 0;

  /** @param {(query: string) => Promise<any>} run */
  constructor(run) {
    this.#run = run;
  }

  /** @param {string | null} query null for nothing more */
  ask(query) {
    this.#next = query;
    if (!this.#busy) this.#work();
  }
  async #work() {
    const turn = this.#turn;
    this.#busy = true;
    while (this.#next !== null) {
      const query = this.#next;
      this.#next = null;
      const res = await this.#run(query).catch(() => null);
      if (turn !== this.#turn) return;
      this.#last = { query, res };
    }
    this.#busy = false;
  }

  /** The answer for this query, once it is there. */
  for(query) {
    return this.#last?.query === query ? this.#last : null;
  }

  reset() {
    this.#turn++;
    this.#busy = false;
    this.#next = null;
    this.#last = null;
  }
}
