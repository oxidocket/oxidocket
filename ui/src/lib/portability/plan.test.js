// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { applyState, checkedKey, countRows, decisions, emailWarnings, freshChoices, groupErrors, groupWarnings, idsText, locate, optionsFor, ownerFix, plainMessage, plainText, resultRows, settingsRows, sniffMismatch, spaceOwner, spacesText, uploadErrorText, userSummary } from './plan.js';

const finding = (code, extra = {}) => ({ code, message: `${code} message`, ...extra });

describe('plan review', () => {
  it('lists record counts in a sensible order, people-friendly, skipping zeros', () => {
    expect(countRows({ watchers: 138, issues: 70, projects: 1, comments: 0, history: 143, users: 11, zz_new: 2 })).toEqual([
      { key: 'projects', label: 'Projects', count: 1 },
      { key: 'issues', label: 'Issues', count: 70 },
      { key: 'history', label: 'History entries', count: 143 },
      { key: 'watchers', label: 'Watchers', count: 138 },
      { key: 'users', label: 'People', count: 11 },
      { key: 'zz_new', label: 'Zz new', count: 2 },
    ]);
  });

  it('counts pages and files, not the pieces they are stored in', () => {
    expect(countRows({ pages: 3, page_versions: 9, attachments: 2, attachment_data: 40, sealed_spaces: 7, spaces: 1 })).toEqual([
      { key: 'pages', label: 'Pages', count: 3 },
      { key: 'page_versions', label: 'Versions of pages', count: 9 },
      { key: 'attachments', label: 'Files', count: 2 },
    ]);
  });

  it('says how many personal spaces come along, and points out those that do not', () => {
    const [yes, no] = [{ owner: 'ada', imported: true }, { owner: 'bob', imported: false }];
    expect(spacesText(undefined)).toBe('');
    expect(spacesText([yes])).toBe('1 personal space will be imported.');
    expect(spacesText([yes, no])).toBe('1 of 2 personal spaces will be imported. The notes say why the others are left out.');
    expect(groupWarnings([finding('space_exists'), finding('space_other_key')]).map((g) => g.level)).toEqual(['high', 'info']);
    expect(groupWarnings([finding('space_account_differs')]).map((g) => g.level)).toEqual(['medium']);
    expect(resultRows({ spaces: 2 })).toContainEqual({ label: 'Personal spaces', value: '2' });
    expect(resultRows({ spaces: 0 }).map((r) => r.label)).not.toContain('Personal spaces');
  });

  it('puts what the server says about spaces in the words of the review', () => {
    expect(plainMessage('the personal space of ada is left out: its owner has another one here. Map the owner to "create" with user_mapping, or let its owner export the space on the old instance, or on a new one restored from this archive. An administrator then has to import that file here, and can read it')).toBe(
      'The personal space of ada is left out: its owner has another one here. Under People, create an account for the owner, or let its owner export the space on the old instance, or on a new one restored from this archive. An administrator then has to import that file here, and can read it.',
    );
    expect(plainMessage('it goes to a new account: activate it, or map its owner to an existing account with user_mapping')).toBe('It goes to a new account: activate it, or choose an existing account for its owner under People.');
  });

  it('says after the import only what can still be done', () => {
    const done = (text) => plainMessage(text, { done: true });
    expect(done('it goes to a new account that nobody can sign on to yet: activate it, or map its owner to an existing account with user_mapping')).toBe('It goes to a new account that nobody can sign on to yet: activate it.');
    expect(done('its owner has another one here. Map the owner to "create" with user_mapping, or let its owner export the space on the old instance')).toBe('Its owner has another one here. Let its owner export the space on the old instance.');
    expect(done('users.ndjson (kim): matched to the account kim by username only: there is no email to confirm it is the same person; check it, or map this user with user_mapping')).toBe('Matched to the account kim by username only: there is no email to confirm it is the same person.');
    expect(done('the archived settings open sign-up')).toBe('The archived settings open sign-up.');
  });

  it('says where a finding is: file, line, record, field', () => {
    expect(locate(finding('invalid_field', { file: 'issues.ndjson', line: 17, record: 'OXI-17', field: 'summary' }))).toBe('issues.ndjson, line 17 · OXI-17 · summary');
    expect(locate(finding('key_taken', { record: 'OXI', field: 'key' }))).toBe('OXI · key');
    expect(locate(finding('no_projects'))).toBe('');
  });

  it('groups errors by file, general ones first, and marks the ones the review can fix', () => {
    const groups = groupErrors([
      finding('invalid_field', { file: 'issues.ndjson', line: 17 }),
      finding('key_taken', { record: 'OXI' }),
      finding('matches_admin', { file: 'users.ndjson', record: 'root' }),
      finding('invalid_field', { file: 'issues.ndjson', line: 3 }),
    ]);
    expect(groups.map((g) => [g.file, g.items.length])).toEqual([
      [null, 1],
      ['issues.ndjson', 2],
      ['users.ndjson', 1],
    ]);
    expect(groups[1].items.map((f) => f.line)).toEqual([3, 17]);
    expect(groups[0].items[0].fix).toBe('key');
    expect(groups[2].items[0].fix).toBe('mapping');
    expect(groups[1].items[0].fix).toBeNull();
    // Errors fixed inline (project keys) can be left out of the list.
    expect(groupErrors([finding('key_taken'), finding('invalid_field', { file: 'a.ndjson' })], { except: ['key'] }).map((g) => g.file)).toEqual(['a.ndjson']);
  });

  it('groups warnings by risk, the dangerous ones first', () => {
    const groups = groupWarnings([
      finding('jira_dropped', { count: 3 }),
      finding('provider_review', { record: 'Corp SSO' }),
      finding('replaces_settings'),
      finding('creates_administrators', { count: 2 }),
      finding('signup_open'),
      finding('unsafe_previews_on'),
      finding('provider_disabled', { record: 'GitHub' }),
      finding('links_dropped', { count: 4 }),
    ]);
    expect(groups.map((g) => [g.level, g.items.map((f) => f.code)])).toEqual([
      ['high', ['provider_review', 'creates_administrators', 'signup_open', 'unsafe_previews_on']],
      ['medium', ['replaces_settings', 'provider_disabled']],
      ['info', ['jira_dropped', 'links_dropped']],
    ]);
    expect(groups[0].title).toBe('Review before applying');
  });

it('asks to check a maximum that existing API tokens are over', () => {
  expect(groupWarnings([{ code: 'tokens_over_maximum', message: 'x' }])[0].title).toBe('Worth checking');
});

it('shows the settings diff in words, nested settings one field at a time', () => {
  const rows = settingsRows({
    instance_name: { before: 'OxiDocket', after: 'Acme Tracker' },
    signup: { before: { mode: 'open', allowed_domains: [] }, after: { mode: 'off', allowed_domains: [] } },
    session_ttl_hours: { before: 24, after: 2000 },
    banner: { before: null, after: { message: '**Welcome**', severity: 'info' } },
    max_token_lifetime_days: { before: null, after: 90 },
    default_project_visibility: { before: 'private', after: 'internal' },
    future_thing: { before: null, after: { a_b: 1 } },
    office_previews_enabled: { before: false, after: true },
    unsafe_previews_enabled: { before: false, after: true },
  });
  expect(rows).toEqual([
    { key: 'banner.message', label: 'Banner message', before: 'No banner', after: '“Welcome”', risky: true },
    { key: 'banner.severity', label: 'Banner severity', before: 'No banner', after: 'Info', risky: true },
    { key: 'default_project_visibility', label: 'New project visibility', before: 'Members only', after: 'Everyone signed on', risky: false },
    { key: 'future_thing.a_b', label: 'Future thing › a b', before: 'none', after: '1', risky: false },
    { key: 'instance_name', label: 'Instance name', before: 'OxiDocket', after: 'Acme Tracker', risky: false },
    { key: 'max_token_lifetime_days', label: 'Maximum API token lifetime', before: 'No maximum', after: '90 days', risky: true },
    { key: 'office_previews_enabled', label: 'Office previews', before: 'Off', after: 'On', risky: true },
    { key: 'session_ttl_hours', label: 'Session length', before: '24 hours', after: '2000 hours', risky: true },
    { key: 'signup.mode', label: 'Who can sign up', before: 'Open to anyone', after: 'Off', risky: true },
    { key: 'unsafe_previews_enabled', label: 'Previews of spreadsheets and old Office files', before: 'Off', after: 'On', risky: true },
  ]);
});

  it('sums up what happens to people', () => {
    const s = userSummary([
      { action: 'match', is_admin: false },
      { action: 'match', is_admin: false },
      { action: 'create_placeholder', is_admin: false },
      { action: 'create_account', is_admin: true, is_active: true },
      { action: 'needs_review', is_admin: false },
    ]);
    expect(s).toEqual([
      { action: 'match', label: 'Matched to existing accounts', count: 2 },
      { action: 'create_placeholder', label: 'New inactive placeholders', count: 1 },
      { action: 'create_account', label: 'Accounts restored', count: 1, admins: 1 },
      { action: 'needs_review', label: 'Need a decision', count: 1 },
    ]);
  });

  it('lists the decisions a plan needs: new project keys, and people to map', () => {
    const plan = {
      projects: [{ archive_key: 'OXI', key: 'OXI' }, { archive_key: 'OPS', key: 'OPS' }],
      users: [
        { archive_id: 'a1', username: 'root', display_name: 'Root', action: 'match', matched_by: 'username', local_id: 'l1', local_username: 'root' },
        { archive_id: 'a2', username: 'kim', display_name: 'Kim', action: 'needs_review', local_id: 'l2', local_username: 'kim' },
        { archive_id: 'a3', username: 'ann', display_name: 'Ann', action: 'match', matched_by: 'id', local_id: 'l3', local_username: 'ann' },
      ],
      errors: [finding('key_taken', { record: 'OXI', field: 'key' }), finding('matches_admin', { file: 'users.ndjson', record: 'root' }), finding('needs_review', { file: 'users.ndjson', record: 'kim' })],
    };
    expect(decisions(plan)).toEqual({
      keys: [{ archiveKey: 'OXI', key: 'OXI', error: 'OXI is taken here: choose a new key for the copy.' }, { archiveKey: 'OPS', key: 'OPS', error: null }],
      people: [
        { archiveId: 'a1', username: 'root', name: 'Root', email: null, reason: 'matches_admin', message: 'matches_admin message', localId: 'l1', localUsername: 'root', localEmail: null, matchedBy: 'username', emailDiffers: false, isNew: false, isOwner: false, isFixed: false },
        { archiveId: 'a2', username: 'kim', name: 'Kim', email: null, reason: 'needs_review', message: 'needs_review message', localId: 'l2', localUsername: 'kim', localEmail: null, matchedBy: null, emailDiffers: false, isNew: false, isOwner: false, isFixed: false },
      ],
      matched: [{ archiveId: 'a3', username: 'ann', name: 'Ann', email: null, reason: 'matched', message: '', localId: 'l3', localUsername: 'ann', localEmail: null, matchedBy: 'id', emailDiffers: false, isNew: false, isOwner: false, isFixed: false }],
      owner: null,
    });
  });

  it('keeps each person in the section the uploaded plan put them in, whatever is chosen', () => {
    const plan = {
      projects: [],
      users: [
        { archive_id: 'a1', username: 'admin', display_name: 'Admin', action: 'create_placeholder', local_id: 'l1', local_username: 'admin' },
        { archive_id: 'a2', username: 'ann', display_name: 'Ann', action: 'match', matched_by: 'id', local_id: 'l2', local_username: 'ann' },
      ],
      errors: [finding('invalid_user', { file: 'users.ndjson', record: 'admin', message: 'users.ndjson (admin): username is already taken here: map this user to an existing account' })],
    };
    const d = decisions(plan, { a2: 'l9' });
    expect(d.people.map((p) => [p.archiveId, p.reason])).toEqual([['a1', 'invalid_user']]);
    expect(d.matched.map((p) => p.archiveId)).toEqual(['a2']);
    // After the choices are dry-run, the plan changes, but the base (as uploaded) keeps the sections.
    const after = { ...plan, errors: [], users: [{ ...plan.users[0], action: 'match', matched_by: 'override' }, { ...plan.users[1], action: 'create_placeholder', matched_by: null }] };
    const d2 = decisions(after, { a1: 'l7', a2: 'create' }, { base: plan });
    expect(d2.people.map((p) => [p.archiveId, p.reason])).toEqual([['a1', 'chosen']]);
    expect(d2.matched.map((p) => [p.archiveId, p.localId])).toEqual([['a2', 'l2']]);
    expect(decisions(plan).people[0].message).toBe('username is already taken here: map this user to an existing account');
  });

  it('builds the options for a dry run or apply from the choices', () => {
    expect(optionsFor({ keys: { OXI: 'OXC' }, mapping: {} }, 1)).toEqual({ project_key: 'OXC' });
    expect(optionsFor({ keys: { OXI: 'oxc ', OPS: '' }, mapping: { a1: 'l1', a2: 'create', a3: '' } }, 2)).toEqual({ project_keys: { OXI: 'OXC' }, user_mapping: { a1: 'l1', a2: 'create' } });
    expect(optionsFor({ keys: {}, mapping: {} }, 1, { retry: true })).toEqual({ retry: true });
    // The plan that was looked at: the server refuses any other.
    expect(optionsFor({}, 1, { seen: { fingerprint: 'f1' } })).toEqual({ fingerprint: 'f1' });
  });

  it('knows when a plan can be applied, and when only a retry would', () => {
    expect(applyState({ ready: true, errors: [], last_failure: null })).toEqual({ can: true, retry: false, reason: '' });
    expect(applyState({ ready: false, errors: [finding('key_taken')], last_failure: null })).toMatchObject({ can: false, retry: false, reason: 'Fix the 1 problem above first.' });
    const failed = { ready: false, errors: [], fingerprint: 'f1', last_failure: { permanent: true, fingerprint: 'f1', message: 'boom' } };
    expect(applyState(failed)).toEqual({ can: false, retry: true, reason: 'The last apply failed with these same choices. Change something, or retry as is.' });
    expect(applyState({ ...failed, last_failure: { ...failed.last_failure, permanent: false } })).toMatchObject({ retry: true });
    expect(applyState({ ready: true, errors: [], applied_at: '2026-12-01T10:00:00Z' })).toMatchObject({ can: false, reason: 'This upload was already imported.' });
  });

  it('only explains regenerated ids when there are some', () => {
    // None regenerated: nothing worth a row.
    expect(resultRows({ ids_regenerated: 0 }).map((r) => r.label)).not.toContain('Ids regenerated');
  });

  it('summarizes an import job result', () => {
    expect(
      resultRows({ projects: [{ archive_key: 'OXI', key: 'OXC', id: 'p1' }], users_created: [{ id: 'u1', archive_id: 'a1', archive_username: 'kim', username: 'kim' }], ids_regenerated: 70, counts: { issues: 70, comments: 5 } }),
    ).toEqual([
      { label: 'Projects', value: 'OXI → OXC' },
      { label: 'Issues', value: '70' },
      { label: 'Comments', value: '5' },
      { label: 'Accounts created', value: '1', detail: ['kim'] },
      { label: 'Ids regenerated', value: '70', hint: 'records whose ids already existed here got new ones' },
    ]);
  });
});

describe('upload errors', () => {
  const e = (status, fields, detail = 'validation failed') => ({ status, fieldErrors: fields, problem: { detail }, message: detail });
  it('points to the right kind when the archive is the other kind', () => {
    expect(uploadErrorText(e(422, { archive: ['this is the archive of a personal space: import it with POST /projects/import'] }), 'instance')).toBe('This is the archive of a personal space. Choose “Project archive” above and upload it again.');
    expect(uploadErrorText(e(422, { archive: ['this is a project archive: import it with POST /projects/import'] }), 'instance')).toBe('This is a project archive. Choose “Project archive” above and upload it again.');
    expect(uploadErrorText(e(422, { archive: ['this is an instance archive: import it with POST /admin/import'] }), 'project')).toBe('This is a whole-instance archive. Choose “Whole instance” above and upload it again.');
  });
  it('says what is wrong with the file, as a sentence', () => {
    expect(uploadErrorText(e(422, { archive: ['the archive is not a valid .tar.zst file: Unknown frame descriptor'] }), 'project')).toBe('The archive is not a valid .tar.zst file: Unknown frame descriptor.');
    expect(uploadErrorText(e(413, null, 'too large'), 'project')).toMatch(/larger than this server accepts/);
    expect(uploadErrorText(e(503, null, 'The server is busy. Wait a minute, then upload the file again.'), 'project')).toBe('The server is busy. Wait a minute, then upload the file again.');
    expect(uploadErrorText({ status: 0, message: 'Network error' }, 'project')).toBe('Network error');
    expect(uploadErrorText({ status: 401, message: 'authentication required' }, 'project')).toBe('Your session expired. Sign on again, then upload the file again.');
  });
});

describe('the owner of a space that comes by itself', () => {
  const person = (name, more = {}) => ({ archive_id: `a-${name}`, username: name, display_name: name, email: null, action: 'create_placeholder', matched_by: null, local_id: `a-${name}`, local_username: name, local_email: null, ...more });
  const match = (how, more = {}) => ({ action: 'match', matched_by: how, local_id: 'l1', local_username: 'ada.here', ...more });
  const planOf = (owner, more = {}) => ({ scope: 'space', projects: [], spaces: [{ owner: 'ada', imported: true }], users: [person('bob'), person('ada', owner)], errors: [], ...more });

  it('can be chosen when they would get a new account, unlike the others', () => {
    const d = decisions(planOf());
    expect(d.owner).toMatchObject({ archiveId: 'a-ada', reason: 'new', isNew: true, isFixed: false, isOwner: true });
    expect([d.people, d.matched]).toEqual([[], []]);
  });
  it('stays there, once, whatever is chosen', () => {
    for (const [before, now] of [[{}, match('override')], [match('email'), {}], [match('email', { action: 'needs_review' }), match('override')]]) {
      const d = decisions(planOf(now), { 'a-ada': 'x' }, { base: planOf(before) });
      expect(d.owner.archiveId).toBe('a-ada');
      expect([d.people, d.matched]).toEqual([[], []]);
    }
    // The account that was chosen is gone: the server leaves its person out.
    expect(decisions({ ...planOf(), users: [person('bob')] }, { 'a-ada': 'x' }, { base: planOf() }).owner.archiveId).toBe('a-ada');
  });
  it('can be nobody else when their own account is here', () => {
    expect(decisions(planOf(match('id'))).owner).toMatchObject({ reason: 'matched', isNew: false, isFixed: true });
  });
  it('is a question for no other archive', () => {
    for (const scope of ['instance', 'project']) {
      const d = decisions(planOf({}, { scope }));
      expect([d.owner, d.people, d.matched]).toEqual([null, [], []]);
    }
    expect(decisions(planOf({}, { spaces: [{ owner: null, imported: false }] })).owner).toBeNull();
  });
  it('decides what helps when the space cannot come', () => {
    const [free, fixed] = [{ isFixed: false }, { isFixed: true }];
    expect(ownerFix('space_owner_differs', free)).toBe('Decide under People above.');
    expect(ownerFix('space_owner_has_one', free)).toBe('Nobody can have two. Under People above, choose another account or a new one.');
    expect(ownerFix('space_owner_has_one', fixed)).toBe('Nobody can have two, and this one can only go back to its owner.');
    expect(ownerFix('personal_spaces_off', free)).toBe('');
    expect(ownerFix('space_owner_has_one', null)).toBe('');
  });
  it('is known after the import, also when the page was loaded again', () => {
    const result = (id, more = {}) => ({ spaces: 1, user_map: { 'a-ada': id, 'a-bob': 'b' }, users_created: [], ...more });
    expect(spaceOwner(planOf(), result('n', { users_created: [{ id: 'n', username: 'ada-imported' }] }))).toEqual({ id: 'n', username: 'ada-imported', isNew: true });
    expect(spaceOwner(planOf(), result('g'), { 'a-ada': { username: 'grace' } })).toEqual({ id: 'g', username: 'grace', isNew: false });
    expect(spaceOwner(planOf(match('email')), result('l1'))).toEqual({ id: 'l1', username: 'ada.here', isNew: false });
    expect(spaceOwner(planOf(), result('g'))).toEqual({ id: 'g', username: '', isNew: false });
    expect(spaceOwner(planOf({}, { scope: 'instance' }), result('g'))).toBeNull();
    expect(spaceOwner(null, result('g'))).toBeNull();
  });
});

describe('result accounts', () => {
  it('names accounts created, and says when one got a different username', () => {
    const rows = resultRows({ users_created: [{ id: 'u1', archive_id: 'a1', archive_username: 'ada', username: 'ada-2' }, { id: 'u2', archive_id: 'a2', archive_username: 'bob', username: 'bob' }] });
    expect(rows).toContainEqual({ label: 'Accounts created', value: '2', detail: ['ada → ada-2 (renamed: ada is taken here)', 'bob'] });
    expect(resultRows({ users_created: [] })).toContainEqual({ label: 'Accounts created', value: '0' });
  });
});

describe('key errors', () => {
  it('explains an invalid key next to its input, not in the problem list', () => {
    const plan = { projects: [{ archive_key: 'OXI', key: 'a b' }], errors: [finding('invalid_key', { record: 'OXI', field: 'key' })] };
    expect(decisions(plan).keys[0].error).toBe('“a b” is not a valid key: 2 to 10 characters, an uppercase letter first, then uppercase letters or digits.');
    expect(groupErrors(plan.errors, { except: ['key'] })).toEqual([]);
  });
});

describe('matched people', () => {
  const plan = {
    projects: [],
    errors: [],
    users: [
      { archive_id: 'a1', username: 'ada', display_name: 'Ada', email: 'ada@old.example', action: 'match', matched_by: 'id', local_id: 'l1', local_username: 'ada', local_email: 'ada@new.example' },
      { archive_id: 'a2', username: 'bob', display_name: 'Bob', email: 'Bob@x.example', action: 'match', matched_by: 'email', local_id: 'l2', local_username: 'robert', local_email: 'bob@x.example' },
      { archive_id: 'a3', username: 'cy', display_name: 'Cy', email: 'cy@x.example', action: 'create_placeholder', local_id: 'l3', local_username: 'cy' },
    ],
  };
  it('lists every matched person with both emails and how they were matched', () => {
    const { matched } = decisions(plan);
    expect(matched.map((p) => [p.username, p.email, p.localUsername, p.localEmail, p.matchedBy, p.emailDiffers])).toEqual([
      ['ada', 'ada@old.example', 'ada', 'ada@new.example', 'id', true],
      ['bob', 'Bob@x.example', 'robert', 'bob@x.example', 'email', false],
    ]);
  });
  it('puts a different email under "Review before applying", unless the server already asks about it', () => {
    const { matched } = decisions(plan);
    const w = emailWarnings(matched);
    expect(w).toEqual([{ code: 'email_differs', record: 'ada', message: 'Ada (ada@old.example) is matched by account id to the account ada here, whose email is ada@new.example. Choose under People whether this is the same person.' }]);
    expect(groupWarnings(w)[0].title).toBe('Review before applying');
    // Flagged by the server (needs_review): asked under People instead, not twice.
    // Flagged by the server (needs_review, field email): decided under People, noted once.
    const flagged = { ...plan, users: [{ ...plan.users[0], action: 'needs_review', matched_by: 'username' }, ...plan.users.slice(1)], errors: [finding('needs_review', { record: 'ada', field: 'email' })] };
    const d = decisions(flagged);
    expect(emailWarnings(d.matched)).toEqual([]);
    expect(d.people.map((p) => [p.username, p.reason, p.emailDiffers])).toEqual([['ada', 'needs_review', true]]);
  });
});

describe('plain language', () => {
  it('turns API instructions into what to do in the review', () => {
    expect(plainMessage('users.ndjson (root): matches the administrator account root by username: confirm with user_mapping (map it to that account, or "create" a placeholder instead), since the import would attribute work to an administrator')).toBe('Matches the administrator account root by username: choose whether this is the same person, since the import would attribute work to an administrator.');
    expect(plainMessage('an account named kim exists here but signs on via ldap, not local; map this user explicitly with user_mapping (to that account or "create")')).toBe('An account named kim exists here but signs on via ldap, not local: choose whether this is the same person.');
    // Markdown from a banner reads as plain text; notes end as sentences.
    expect(plainMessage('the archived settings show an info banner to every user: “Hello **all**, see `docs`”')).toBe('The archived settings show an info banner to every user: “Hello all, see docs”.');
    expect(plainText('Hello **all**')).toBe('Hello all');
    expect(plainText('__Bold__ start and **two words** end')).toBe('Bold start and two words end');
    // Underscores inside names are not markup.
    expect(plainText('see snake__case__name and a_b_c')).toBe('see snake__case__name and a_b_c');
    expect(plainText('a lone ** stays')).toBe('a lone ** stays');
    expect(plainMessage('project OXI: the key OXI is already in use here; choose a new key (option project_key or project_keys)')).toBe('Project OXI: the key OXI is already in use here; choose a new key.');
  });
  it('words the username-only and email checks without option names', () => {
    expect(plainMessage('users.ndjson (kim): matched to the account kim by username only: there is no email to confirm it is the same person; check it, or map this user with user_mapping')).toBe('Matched to the account kim by username only: there is no email to confirm it is the same person. Check it under People.');
    expect(plainMessage("matches the account ada by username, but its email here differs from the archive's; map this user explicitly with user_mapping (to that account or \"create\")")).toBe("Matches the account ada by username, but its email here differs from the archive's: choose whether this is the same person.");
    expect(groupWarnings([finding('matched_by_username')])[0].title).toBe('Worth checking');
  });

  it('names the right archive kind in both directions, without API paths', () => {
    const e = (msg) => ({ status: 422, fieldErrors: { archive: [msg] } });
    expect(uploadErrorText(e('this is a full-instance archive: import it with POST /admin/import'), 'project')).toBe('This is a whole-instance archive. Choose “Whole instance” above and upload it again.');
    expect(uploadErrorText(e('this is a project archive: import it with POST /projects/import'), 'instance')).toBe('This is a project archive. Choose “Project archive” above and upload it again.');
    expect(uploadErrorText(e('this is a project archive: import it with POST /projects/import'), 'jira')).toBe('This is a project archive. Choose “Project archive” above and upload it again.');
  });
  it('says what happens to issue keys', () => {
    expect(idsText(true)).toBe('Issue keys kept');
    expect(idsText(false)).toBe('Copied with new keys');
  });
});

describe('file sniffing', () => {
  const bytes = (s) => (typeof s === 'string' ? new TextEncoder().encode(s) : Uint8Array.from(s));
  const ZSTD = [0x28, 0xb5, 0x2f, 0xfd, 0x04, 0x00];
  it('says which option to choose when the file is the other kind', () => {
    expect(sniffMismatch(bytes('{"issues": []}'), 'project')).toBe('This looks like a Jira export, not an OxiDocket archive. Choose “Jira project” above and upload it again.');
    expect(sniffMismatch(bytes('\ufeff  [{"key": "A-1"}]'), 'instance')).toMatch(/Choose “Jira project”/);
    expect(sniffMismatch(bytes('Issue key,Summary\nA-1,x'), 'project')).toMatch(/Choose “Jira project”/);
    expect(sniffMismatch(bytes(ZSTD), 'jira')).toBe('This is an OxiDocket archive, not a Jira export. Choose “Project archive” or “Whole instance” above and upload it again.');
  });
  it('lets matching or unknown files through to the server', () => {
    expect(sniffMismatch(bytes(ZSTD), 'project')).toBeNull();
    expect(sniffMismatch(bytes('{"issues": []}'), 'jira')).toBeNull();
    expect(sniffMismatch(bytes([0x00, 0x01, 0xff, 0xfe]), 'project')).toBeNull();
    expect(sniffMismatch(bytes(''), 'jira')).toBeNull();
  });
});

describe('choices', () => {
  it('keep the picked accounts (for showing who), without sending them', () => {
    const c = { ...freshChoices(), mapping: { a1: 'u9' }, accounts: { a1: { id: 'u9', username: 'grace', display_name: 'Grace' } } };
    expect(freshChoices()).toEqual({ keys: {}, mapping: {}, accounts: {}, copies: {} });
    expect(optionsFor(c, 1)).toEqual({ user_mapping: { a1: 'u9' } });
  });
});

describe('copies', () => {
  it('sends the name and colour of a copy with its new key (part of the dry run)', () => {
    const c = { ...freshChoices(), keys: { OXI: 'oxc', OPS: '' }, copies: { OXI: { name: ' OxiDocket (copy) ', color: '#4f8fd8' }, OPS: { name: 'Ops (copy)' } } };
    expect(optionsFor(c, 2)).toEqual({ project_keys: { OXI: 'OXC' }, project_details: { OXI: { name: 'OxiDocket (copy)', color: '#4f8fd8' } } });
    expect(optionsFor({ ...c, copies: { OXI: { name: '  ' } } }, 2)).toEqual({ project_keys: { OXI: 'OXC' } });
  });
  it('re-checks the plan when the name or colour of a copy changes', () => {
    const a = { ...freshChoices(), keys: { OXI: 'OXC' } };
    expect(checkedKey({ ...a, copies: { OXI: { name: 'x' } } })).not.toBe(checkedKey(a));
    expect(checkedKey({ ...a, accounts: { a1: {} } })).toBe(checkedKey(a));
  });
});
