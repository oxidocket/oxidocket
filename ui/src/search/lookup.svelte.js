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
  /** Until nothing more waits. */
  #working = Promise.resolve();
  #run;

  /** @param {(query: string) => Promise<any>} run */
  constructor(run) {
    this.#run = run;
  }

  /** @param {string | null} query null for nothing more */
  ask(query) {
    this.#next = query;
    if (!this.#busy) this.#working = this.#work();
  }
  async #work() {
    this.#busy = true;
    while (this.#next !== null) {
      const query = this.#next;
      this.#next = null;
      const res = await this.#run(query).catch(() => null);
      this.#last = { query, res };
    }
    this.#busy = false;
  }

  /** The answer for this query; null if it failed, or a newer one was asked for first. */
  async get(query) {
    this.ask(query);
    await this.#working;
    return this.for(query)?.res ?? null;
  }

  /** The answer for this query, once it is there. */
  for(query) {
    return this.#last?.query === query ? this.#last : null;
  }

  /** For the next person. The answer to a request on its way never comes (lib/api.js). */
  reset() {
    this.#busy = false;
    this.#next = null;
    this.#last = null;
  }
}
