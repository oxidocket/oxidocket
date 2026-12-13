// SPDX-License-Identifier: MPL-2.0

// In-memory mock data, persisted to localStorage so reloads keep state.
const KEY = 'oxidocket.mock.db';
// Bump when the seed data or its shape changes; stale saved data is discarded.
const SEED_VERSION = 2;

const now = Date.now();
const ago = (days, hours = 0) => new Date(now - days * 864e5 - hours * 36e5).toISOString();
let n = 0;
export const id = () => {
  const hex = (now + ++n).toString(16).padStart(12, '0');
  const rand = Array.from(crypto.getRandomValues(new Uint8Array(10)), (b) => b.toString(16).padStart(2, '0')).join('');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-7${rand.slice(0, 3)}-8${rand.slice(3, 6)}-${rand.slice(6, 18)}`;
};

function seedUsers() {
  const mk = (username, display_name, extra = {}) => ({
    id: id(),
    username,
    email: `${username}@example.com`,
    display_name,
    avatar_url: null,
    is_admin: false,
    is_active: true,
    auth_source: 'local',
    created_at: ago(120),
    last_login_at: ago(1),
    password: 'oxidocket',
    ...extra,
  });
  return [
    mk('ada', 'Ada Lovelace', { is_admin: true, last_login_at: ago(0, 2) }),
    mk('grace', 'Grace Hopper'),
    mk('linus', 'Linus Torvalds'),
    mk('margaret', 'Margaret Hamilton'),
    mk('ken', 'Ken Thompson', { auth_source: 'ldap' }),
  ];
}

function seed(scenario) {
  const users = seedUsers();
  const ref = (u) => ({ id: u.id, username: u.username, display_name: u.display_name, avatar_url: u.avatar_url });
  const [ada, grace, linus, margaret, ken] = users;
  const project = (key, name, description, lead, color, extra = {}) => ({
    id: id(),
    key,
    name,
    description,
    lead: ref(lead),
    visibility: 'private',
    color,
    icon: null,
    is_archived: false,
    created_at: ago(90),
    updated_at: ago(2),
    my_role: 'admin',
    ...extra,
  });
  const projects =
    scenario === 'empty'
      ? []
      : [
          project('OXI', 'OxiDocket', 'The tracker tracking itself.', ada, '#3fb889'),
          project('PLAT', 'Platform', 'Kubernetes, CI and the paved road.', linus, '#4f8fd8', { visibility: 'internal', my_role: 'member' }),
          project('PAY', 'Payments', 'Checkout, billing and invoicing.', grace, '#d9894a', { my_role: 'member' }),
          project('MOB', 'Mobile', 'iOS and Android apps.', margaret, '#9a6fe0', { my_role: 'viewer', updated_at: ago(12) }),
          project('DOCS', 'Documentation', 'Guides, API reference and the handbook.', ken, '#d4b13f', { visibility: 'internal' }),
          project('SEC', 'Security', 'Audits, pentest findings and hardening.', ada, '#d9594f'),
        ];
  return {
    users,
    projects,
    prefs: { [ada.id]: { theme: 'dark' } },
    tokens: [
      { id: id(), user_id: ada.id, name: 'CI pipeline', token_prefix: 'odk_7Hq2', scopes: ['read', 'write'], created_at: ago(40), last_used_at: ago(0, 3), expires_at: new Date(now + 50 * 864e5).toISOString() },
      { id: id(), user_id: ada.id, name: 'Grafana dashboard', token_prefix: 'odk_Lm9X', scopes: ['read'], created_at: ago(200), last_used_at: ago(31), expires_at: null },
    ],
    sessions: [
      { id: 's-current', user_id: ada.id, created_at: ago(0, 1), last_seen_at: ago(0), expires_at: new Date(now + 14 * 864e5).toISOString(), user_agent: navigator.userAgent, ip: '127.0.0.1', current: true },
      { id: 's-phone', user_id: ada.id, created_at: ago(6), last_seen_at: ago(0, 5), expires_at: new Date(now + 8 * 864e5).toISOString(), user_agent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1', ip: '10.0.4.18', current: false },
      { id: 's-work', user_id: ada.id, created_at: ago(11), last_seen_at: ago(2), expires_at: new Date(now + 3 * 864e5).toISOString(), user_agent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36 Edg/131.0', ip: '192.168.1.44', current: false },
    ],
    currentUser: null,
    failedLogins: 0,
  };
}

export function load(scenario) {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? 'null');
    if (saved?.version === SEED_VERSION && saved.scenario === scenario) return saved.db;
  } catch {
    /* corrupt: reseed */
  }
  return seed(scenario);
}

export function save(scenario, db) {
  try {
    localStorage.setItem(KEY, JSON.stringify({ version: SEED_VERSION, scenario, db }));
  } catch {
    /* ignore */
  }
}

export function resetDb() {
  localStorage.removeItem(KEY);
}

export const publicUser = ({ password: _p, ...u }) => u;
export const userRef = (u) => ({ id: u.id, username: u.username, display_name: u.display_name, avatar_url: u.avatar_url });
