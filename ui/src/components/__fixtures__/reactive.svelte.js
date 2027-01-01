// SPDX-License-Identifier: MPL-2.0

/** Props that a plain test can change. */
export function reactive(props) {
  const state = $state(props);
  return state;
}
