// SPDX-License-Identifier: MPL-2.0

// jsdom knows no Trusted Types. This does what a browser does under our
// Content-Security-Policy: a string is refused where it would be read as HTML
// or as the address of a script, and so is a policy that the server does not name.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

/** The policies in the CSP that the server sends. */
export function allowedPolicies() {
  const app = readFileSync(join(import.meta.dirname, '../../../crates/oxidocket/src/app.rs'), 'utf8');
  const csp = /const CSP: &str = "([^"]*)"/.exec(app)[1].replace(/\\\n\s*/g, '');
  if (!csp.includes("require-trusted-types-for 'script'")) return null;
  return /trusted-types ([^;]+)/.exec(csp.replace('require-trusted-types-for', ''))[1].trim().split(' ');
}

class Trusted {
  #text;
  constructor(text) {
    this.#text = text;
  }
  toString() {
    return this.#text;
  }
}
class TrustedHTML extends Trusted {}
class TrustedScriptURL extends Trusted {}

/**
 * Call it before the app is imported.
 * @returns {{ policies: string[], refused: string[] }} the policies that were made, and what was refused, also when someone caught the error
 */
export function enforceTrustedTypes() {
  const allowed = allowedPolicies() ?? [];
  const policies = [];
  const refused = [];
  const refuse = (what) => {
    refused.push(what);
    throw new TypeError(`Trusted Types: ${what}`);
  };
  const need = (type, value, sink) => {
    if (!(value instanceof type)) refuse(`${sink} got ${String(value).slice(0, 80)}`);
    return String(value);
  };

  const make = (type, rule) => (value, ...rest) => {
    if (!rule) refuse('this policy has no such rule');
    return new type(String(rule(String(value), ...rest)));
  };
  globalThis.window.trustedTypes = globalThis.trustedTypes = {
    defaultPolicy: null,
    getAttributeType: () => null,
    createPolicy(name, rules) {
      if (!allowed.includes(name) || policies.includes(name)) refuse(`policy ${name}`);
      policies.push(name);
      return { name, createHTML: make(TrustedHTML, rules.createHTML), createScriptURL: make(TrustedScriptURL, rules.createScriptURL) };
    },
  };

  for (const name of ['innerHTML', 'outerHTML']) {
    const own = Object.getOwnPropertyDescriptor(Element.prototype, name);
    Object.defineProperty(Element.prototype, name, {
      ...own,
      set(value) {
        own.set.call(this, need(TrustedHTML, value, name));
      },
    });
  }
  const parse = DOMParser.prototype.parseFromString;
  DOMParser.prototype.parseFromString = function (html, type) {
    return parse.call(this, need(TrustedHTML, html, 'parseFromString'), type);
  };
  globalThis.Worker = class extends EventTarget {
    constructor(address) {
      super();
      this.address = need(TrustedScriptURL, address, 'Worker');
    }
    postMessage() {}
    terminate() {}
  };
  return { policies, refused };
}
