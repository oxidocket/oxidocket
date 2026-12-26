// SPDX-License-Identifier: MPL-2.0

import { typedText } from './typeahead.js';

const PAUSE = 1000;
let stop = () => {};

/**
 * An editor had to close under someone who is typing. Their letters mean none
 * of the shortcuts they are: take the keys until they pause.
 * @returns {() => void} ends it
 */
export function takeStrayKeys() {
  stop();
  let pause;
  const take = (e) => {
    if (typedText(e) === null && e.key !== 'Backspace' && e.key !== 'Delete') return;
    e.preventDefault();
    e.stopPropagation();
    wait();
  };
  const end = () => (clearTimeout(pause), removeEventListener('keydown', take, true));
  const wait = () => (clearTimeout(pause), (pause = setTimeout(end, PAUSE)));
  stop = end;
  addEventListener('keydown', take, true);
  wait();
  return end;
}
