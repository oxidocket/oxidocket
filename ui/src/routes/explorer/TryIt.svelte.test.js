// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, tick, unmount } from 'svelte';

vi.mock('../../lib/api.js', async (original) => ({
  ...(await original()),
  api: {
    send: vi.fn(async () => ({ ok: true, status: 200, statusText: 'OK', headers: {}, data: { ok: true }, text: '{"ok":true}', ms: 3 })),
  },
}));

const { api } = await import('../../lib/api.js');
const { default: TryIt } = await import('./TryIt.svelte');

const getUser = {
  id: 'getUser',
  method: 'GET',
  apiPath: '/users/{id}',
  parameters: [
    { name: 'id', in: 'path', required: true, schema: { type: 'string' } },
    { name: 'expand', in: 'query', required: false, schema: { type: 'string' } },
  ],
  responses: {},
};
const listIssues = {
  id: 'listIssues',
  method: 'GET',
  apiPath: '/projects/{key}/issues',
  parameters: [
    { name: 'key', in: 'path', required: true, schema: { type: 'string' } },
    { name: 'limit', in: 'query', required: false, schema: { type: 'integer' } },
  ],
  responses: {},
};

function type(input, value) {
  input.value = value;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
}
const sendButton = () => [...document.querySelectorAll('button')].find((b) => b.textContent.includes('Send request'));

let component;
afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = '';
  vi.clearAllMocks();
});

describe('TryIt', () => {
  it('fills path and query parameters and sends the request', async () => {
    const errors = vi.spyOn(console, 'error');
    component = mount(TryIt, { target: document.body, props: { doc: {}, op: getUser } });
    flushSync();

    const [id, expand] = document.querySelectorAll('.params input');
    expect(sendButton().disabled).toBe(true); // `id` is required
    type(id, 'u 1');
    type(expand, 'roles');
    expect(sendButton().disabled).toBe(false);

    sendButton().click();
    await tick();
    await vi.waitFor(() => expect(api.send).toHaveBeenCalled());
    expect(api.send).toHaveBeenCalledWith('GET', '/users/u%201?expand=roles', expect.anything());
    expect(errors).not.toHaveBeenCalled();
  });

  it('starts from a body of required fields and sends header parameters', async () => {
    const getBoard = {
      id: 'updateBoard',
      method: 'PATCH',
      apiPath: '/boards/{id}',
      parameters: [
        { name: 'id', in: 'path', required: true, schema: { type: 'string' } },
        { name: 'If-Match', in: 'header', required: false, schema: { type: 'string' }, description: 'The ETag you started from' },
      ],
      requestBody: {
        content: {
          'application/json': {
            schema: { type: 'object', required: ['name'], properties: { name: { type: 'string' }, expected_version: { type: 'integer' }, columns: { type: 'array' } } },
          },
        },
      },
      responses: {},
    };
    component = mount(TryIt, { target: document.body, props: { doc: {}, op: getBoard } });
    flushSync();
    expect(JSON.parse(document.querySelector('#try-body').value)).toEqual({ name: 'Sample project' });

    const [id, ifMatch] = document.querySelectorAll('.params input');
    type(id, 'b1');
    type(ifMatch, '"7"');
    sendButton().click();
    await vi.waitFor(() => expect(api.send).toHaveBeenCalled());
    const [method, url, opts] = api.send.mock.calls[0];
    expect([method, url]).toEqual(['PATCH', '/boards/b1']);
    expect(opts.headers).toEqual({ 'If-Match': '"7"' });
    expect(JSON.parse(opts.raw)).toEqual({ name: 'Sample project' });
  });

  it('resets parameters when the operation changes', async () => {
    const props = $state({ doc: {}, op: getUser });
    component = mount(TryIt, { target: document.body, props });
    flushSync();
    type(document.querySelector('.params input'), 'u1');

    props.op = listIssues;
    flushSync();
    const inputs = document.querySelectorAll('.params input');
    expect([...inputs].map((i) => i.value)).toEqual(['', '']);
    type(inputs[0], 'OXI');
    sendButton().click();
    await vi.waitFor(() => expect(api.send).toHaveBeenCalledWith('GET', '/projects/OXI/issues', expect.anything()));
  });
});
