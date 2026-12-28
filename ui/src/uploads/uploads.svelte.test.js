// SPDX-License-Identifier: MPL-2.0
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { api } from '../lib/api.js';
import { smallerCopy } from './photos.js';
import { contentUrl } from '../lib/attachments.js';
import { bytes, chunk, credentials, png } from './testFiles.js';
import { testPhotos } from './testPhotos.js';
import { uploadId as id, uploadsByHand } from './testUploads.js';
import { cleanText, follow, forgetUploads, take, uploadOf, uploadsIn, watchUploads, wentAlong } from './uploads.svelte.js';

vi.mock('./photos.js', async (original) => ({ ...(await original()), smallerCopy: vi.fn() }));

const PNG = '\x89PNG\r\n\x1a\n';
const picture = (name = 'a.png') => new File([bytes(PNG)], name);
const pdf = (name = 'r.pdf') => new File(['%PDF-1.7'], name);

/** Loaded with the first picture. */
beforeAll(() => import('./place.js'));

let sent;
let settled;
let usage;
beforeEach(() => {
  ({ sent, settled } = uploadsByHand());
  usage = { files: 0, bytes: 0, max_bytes: 1e9, max_file_bytes: 25 * 2 ** 20 };
  vi.spyOn(api, 'get').mockImplementation(async () => usage);
  vi.spyOn(api, 'delete').mockResolvedValue(null);
});
afterEach(() => {
  forgetUploads();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe('when the person signs out', () => {
  it('stops what runs, and starts afresh for the next one', async () => {
    const mine = await take([picture(), picture(), picture(), picture()], 'OXI');
    await settled();
    expect(sent).toHaveLength(3);
    const text = `![](${contentUrl(mine[0].id)})`;
    forgetUploads();
    expect(sent.every((s) => s.signal.aborted)).toBe(true);
    await settled();
    // The one that waited is not sent.
    expect(sent).toHaveLength(3);
    expect(uploadOf(mine[0].id, 'OXI')).toBeNull();
    expect(cleanText(text, 'OXI')).toBe(text);
    // Three at once again, and no more.
    await take([picture(), picture(), picture(), picture()], 'OXI');
    await settled();
    expect(sent).toHaveLength(6);
  });
  it('drops files that were being looked at', async () => {
    const taking = take([picture()], 'OXI');
    forgetUploads();
    expect(await taking).toEqual([]);
    await settled();
    expect(sent).toEqual([]);
  });
});

describe('an upload', () => {
  it('goes from start to end, and tells of each step', async () => {
    const seen = [];
    const stop = watchUploads((u) => seen.push([u.state, u.progress, u.isChecking]));
    const [upload] = await take([picture('Größe.png')], 'OXI');
    await settled();
    expect([sent[0].path, sent[0].headers['Content-Disposition']]).toEqual(['/projects/OXI/attachments', "attachment; filename*=UTF-8''Gr%C3%B6%C3%9Fe.png"]);
    sent[0].onProgress(0.5);
    sent[0].done(id(1));
    await settled();
    stop();
    expect(seen).toEqual([['waiting', 0, false], ['waiting', 0, true], ['waiting', 0, false], ['running', 0, false], ['running', 0.5, false], ['done', 1, false]]);
    expect([upload.isImage, upload.attachment.id]).toEqual([true, id(1)]);
  });

  it('is one of three at a time, also after a failure and a cancel', async () => {
    const uploads = await take(Array.from({ length: 6 }, () => pdf()), 'OXI');
    await settled();
    expect(sent).toHaveLength(3);
    uploads[4].stop();
    sent[0].refuse(500, { title: 'x' });
    uploads[1].stop();
    await settled();
    expect(uploads.map((u) => u.state)).toEqual(['failed', 'canceled', 'running', 'running', 'canceled', 'running']);
    expect(sent).toHaveLength(5);
    sent.slice(2).forEach((s, i) => s.done(id(i)));
    await settled();
    await take([pdf(), pdf(), pdf(), pdf()], 'OXI');
    await settled();
    expect(sent).toHaveLength(8);
  });

  it('waits when another tab uploads as well', async () => {
    const [upload] = await take([pdf()], 'OXI');
    await settled();
    sent[0].refuse(429, { title: 'x' }, new Headers({ 'retry-after': '0' }));
    await settled();
    expect([upload.state, sent.length]).toEqual(['running', 2]);
  });

  it('gives up when it is told to wait again and again', async () => {
    const [upload] = await take([pdf()], 'OXI');
    await settled();
    for (let i = 0; i < 6; i++) {
      sent[i].refuse(429, { title: 'x' }, new Headers({ 'retry-after': '0' }));
      await settled();
    }
    expect([upload.state, sent.length]).toEqual(['failed', 6]);
    expect(upload.problem.text).toContain('Try again in a moment');
  });

  it('stays canceled when the answer comes after that', async () => {
    const late = Promise.withResolvers();
    api.upload.mockReturnValueOnce(late.promise);
    const [upload] = await take([pdf()], 'OXI');
    await vi.waitFor(() => expect(api.upload).toHaveBeenCalled());
    upload.stop();
    late.resolve({ id: id(1), inline: false });
    await settled();
    expect([upload.state, upload.attachment]).toEqual(['canceled', null]);
  });

  it('is stopped when it starts a second time', async () => {
    const [upload] = await take([pdf()], 'OXI');
    await settled();
    upload.start();
    expect(sent[0].signal.aborted).toBe(true);
    await settled();
    expect([upload.state, sent.map((s) => s.open)]).toEqual(['running', [false, true]]);
  });

  it('starts again after a cancel or a failure', async () => {
    const [upload] = await take([pdf()], 'OXI');
    await settled();
    upload.stop();
    expect(upload.state).toBe('canceled');
    upload.start();
    await settled();
    sent[1].done(id(2), { inline: false });
    await settled();
    expect([upload.state, upload.attachment.id]).toEqual(['done', id(2)]);
  });

  it('is not sent when it is empty or too large', async () => {
    usage.max_file_bytes = 4;
    const uploads = await take([new File([], 'e.txt'), pdf()], 'OXI');
    await settled();
    expect(sent).toHaveLength(0);
    expect(uploads.map((u) => u.problem.text)).toEqual(['The file is empty.', 'It is 8 bytes. A file can be up to 4 bytes here.']);
  });

  it.each([
    [413, { type: 'payload_too_large', detail: 'the file is larger than the limit of 25 MiB' }, 'up to 25 MB'],
    [409, { type: 'attachment_quota_exceeded' }, 'no space left'],
    [409, { type: 'unused_quota_exceeded' }, 'no text uses'],
    [403, { type: 'forbidden' }, 'can no longer'],
    [404, { type: 'not_found' }, 'can no longer'],
    [0, { detail: 'The upload did not reach the server. Check your connection and try again.' }, 'connection'],
  ])('says why it was refused: %s %j', async (status, problem, text) => {
    const [upload] = await take([pdf()], 'OXI');
    await settled();
    sent[0].refuse(status, problem);
    await settled();
    expect([upload.state, upload.problem.code]).toEqual(['failed', problem.type ?? '']);
    expect(upload.problem.text).toContain(text);
  });

  it('fails when a picture turns out to be none', async () => {
    const [upload] = await take([picture()], 'OXI');
    await settled();
    sent[0].done(id(1), { inline: false });
    await settled();
    expect(upload.problem.code).toBe('not_an_image');
  });
});

describe('the text to save', () => {
  it('has what has arrived, by the id of the server, and nothing else', async () => {
    const [a, b] = await take([picture(), pdf()], 'OXI');
    const text = `x\n\n![](${contentUrl(a.id)})\n\n::file[r.pdf]{ref=${b.id}}\n\ny`;
    await settled();
    expect(cleanText(text, 'OXI')).toBe('x\n\ny');
    // A picture is looked at first.
    await vi.waitFor(() => expect(sent.map((s) => s.file.name)).toEqual(['r.pdf', 'a.png']));
    sent[0].done(id(2), { inline: false });
    await settled();
    expect(cleanText(text, 'OXI')).toBe(`x\n\n::file[r.pdf]{ref=${id(2)}}\n\ny`);
    sent[1].refuse(500, {});
    await settled();
    expect(cleanText(text, 'OXI')).not.toContain(a.id);
    expect(uploadsIn([a.id, id(9), b.id], 'OXI')).toEqual([a, b]);
    expect(cleanText('same', 'OXI')).toBe('same');
  });

  it('gets the files again when it goes to another project', async () => {
    const [a] = await take([picture()], 'OXI');
    await settled();
    sent[0].done(id(1));
    await settled();
    const text = `![](${contentUrl(a.id)}) ![](${contentUrl(id(1))})`;
    follow([a.id, id(1), id(7)], 'WEB');
    follow([a.id, id(1), id(7)], 'WEB');
    await settled();
    expect(sent.slice(1).map((s) => s.path)).toEqual(['/projects/WEB/attachments', '/projects/WEB/attachments']);
    expect(cleanText(text, 'WEB').trim()).toBe('');
    sent[1].done(id(11));
    sent[2].done(id(12));
    await settled();
    expect(cleanText(text, 'WEB')).toBe(`![](${contentUrl(id(11))}) ![](${contentUrl(id(12))})`);
    expect(cleanText(text, 'OXI')).toBe(`![](${contentUrl(id(1))}) ![](${contentUrl(id(1))})`);
    follow([id(11)], 'WEB');
    expect(uploadOf(id(11), 'WEB')).toBeNull();
  });
});

describe('the place in a photo', () => {
  const photo = () => new File([testPhotos().jpeg], 'garden.jpg', { type: 'image/jpeg' });
  const says = async (s) => Buffer.from(await s.file.arrayBuffer()).includes('Quillhaven');
  it('is gone before anything is sent', async () => {
    const [u] = await take([photo()], 'OXI');
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    expect([u.place, await says(sent[0])]).toEqual(['removed', false]);
  });
  it('stays if the person wants it, and goes again', async () => {
    const [u] = await take([photo()], 'OXI');
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    sent[0].done(id(1));
    await settled();
    const text = `![](${contentUrl(u.id)})`;
    u.keepPlace();
    expect(cleanText(text, 'OXI')).not.toContain('attachments');
    expect(api.delete).toHaveBeenCalledWith(`/attachments/${id(1)}?unused_only=true`);
    await settled();
    expect([u.place, await says(sent[1])]).toEqual(['kept', true]);
    sent[1].done(id(2));
    await settled();
    // In another project it is the same photo, with what was decided.
    follow([u.id], 'WEB');
    await settled();
    expect([uploadOf(u.id, 'WEB').place, await says(sent[2])]).toEqual(['kept', true]);
    u.keepPlace(false);
    await settled();
    expect([u.place, await says(sent[3])]).toEqual(['removed', false]);
  });
  it('is asked about if it cannot be read, and nothing is sent before', async () => {
    const [u] = await take([new File([bytes('\xff\xd8\xff\xe1\xff\xff')], 'odd.jpg')], 'OXI');
    await settled();
    expect([u.state, u.isUnderWay, sent.length]).toEqual(['asking', false, 0]);
    u.start();
    await settled();
    expect([u.state, sent.length]).toEqual(['asking', 0]);
    u.keepPlace();
    await settled();
    expect([u.state, u.place, u.canRemovePlace, sent.length]).toEqual(['running', 'kept', false, 1]);
  });
  it('knows that the Content Credentials went too, also in another project and after a change of mind', async () => {
    const signed = png(chunk('caBX', credentials('{"exif:GPSLatitude":"48,8.25N"}')));
    const [u] = await take([new File([signed], 'signed.png')], 'OXI');
    await settled();
    expect([u.place, u.unsigned, sent[0].file.size]).toEqual(['removed', true, png().length]);
    follow([u.id], 'OTH');
    expect(uploadOf(u.id, 'OTH').unsigned).toBe(true);
    u.keepPlace();
    await settled();
    expect(sent.at(-1).file.size).toBe(signed.length);
    u.keepPlace(false);
    await settled();
    expect([u.place, u.unsigned, sent.at(-1).file.size]).toEqual(['removed', true, png().length]);
  });
  it('is not sent when it is canceled while it is looked at', async () => {
    const taking = take([photo()], 'OXI');
    const [u] = await taking;
    u.stop();
    await settled();
    expect([u.state, sent.length]).toEqual(['canceled', 0]);
  });
  it('says that it is looked at, also behind others, and stops saying so when it is canceled', async () => {
    const checked = new Set();
    const stop = watchUploads((u) => {
      if (!u.isChecking) return;
      checked.add(u);
      // The second one, whose turn has not come.
      if (checked.size === 2) u.stop();
    });
    const [a, b] = await take([photo(), photo()], 'OXI');
    await settled();
    stop();
    expect(checked).toEqual(new Set([a, b]));
    expect([a.state, a.isChecking, b.state, b.isChecking]).toEqual(['running', false, 'canceled', false]);
  });
});

it('has a name without characters that nobody sees', async () => {
  const [u] = await take([new File(['x'], 'invoice\u202egnp.exe'), new File(['x'], '\u200b')], 'OXI');
  expect(u.name).toBe('invoicegnp.exe');
  expect(uploadsIn([u.id], 'OXI')[0].name).toBe('invoicegnp.exe');
});

describe('a smaller copy', () => {
  const start = async () => {
    const [u] = await take([picture()], 'OXI');
    await settled();
    sent[0].done(id(1));
    await settled();
    const copy = Promise.withResolvers();
    smallerCopy.mockReturnValueOnce(copy.promise);
    return { u, copy, text: `![](${contentUrl(u.id)})` };
  };
  it('never lets the photo as it was be saved, from the moment it is asked for', async () => {
    const { u, copy, text } = await start();
    expect(cleanText(text, 'OXI')).toContain(id(1));
    u.useSmaller();
    expect(u.isUnderWay).toBe(true);
    expect(cleanText(text, 'OXI')).not.toContain(id(1));
    expect(api.delete).toHaveBeenCalledWith(`/attachments/${id(1)}?unused_only=true`);
    copy.resolve(picture('small.png'));
    await settled();
    sent[1].done(id(2));
    await settled();
    expect(sent[1].file.name).toBe('small.png');
    expect(cleanText(text, 'OXI')).toContain(id(2));
  });
  it('uploads nothing when the copy fails or is canceled', async () => {
    const { u, copy, text } = await start();
    u.useSmaller();
    copy.reject(new Error('No memory.'));
    await settled();
    expect(u.state).toBe('failed');
    expect(cleanText(text, 'OXI')).not.toContain('attachments');
    const again = Promise.withResolvers();
    smallerCopy.mockReturnValueOnce(again.promise);
    u.useSmaller();
    u.stop();
    again.resolve(picture());
    await settled();
    expect([u.state, sent.length]).toEqual(['canceled', 1]);
  });
});

it('knows a file that went along with its page only once, however often the page is told', async () => {
  const [mine] = await take([picture()], 'OXI');
  await settled();
  sent[0].done();
  await settled();
  const ids = new Map([[id(1), id(1)]]);
  wentAlong(ids, 'NEW');
  const there = uploadOf(mine.id, 'NEW');
  expect(there).toMatchObject({ state: 'done', attachment: { id: id(1) } });
  wentAlong(ids, 'NEW');
  expect(uploadOf(mine.id, 'NEW')).toBe(there);
});
