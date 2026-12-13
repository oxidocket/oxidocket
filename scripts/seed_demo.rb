#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Seed a running OxiDocket with realistic demo data, entirely through the
# public API (the same calls any client makes).
#
#   ruby scripts/seed_demo.rb [--url http://localhost:8080] [--user admin] [--password ...]
#                             [--bulk 1200] [--live] [--backdate-db postgres://...]
#
# Creates a team of people, three projects (one archived-ready, one with
# restricted workflow transitions), epics with stories and sub-tasks,
# comments, links and labels, plus a `LOAD` project with --bulk issues for
# performance testing. Safe to re-run: existing users and projects are kept,
# and issues are only created in projects that have none.
#
# Boards: OXI gets a Kanban board and a Scrum board with four closed sprints,
# an active one and a planned one; MOB and LOAD get Kanban boards. Reports
# replay issue history, which the API always stamps with the current time,
# so a fresh seed has flat charts. --backdate-db (development only: it
# writes to the database directly with psql) spreads OXI's seeded history
# back over the sprints' planned dates, once, so burndown, velocity, CFD and
# cycle time look like a real team's.
#
# --live keeps making small changes as other people every few seconds, so you
# can watch live updates arrive in the UI.
#
# Env fallbacks: OXIDOCKET_URL, OXIDOCKET_ADMIN_USER, OXIDOCKET_ADMIN_PASSWORD.

require "json"
require "net/http"
require "optparse"
require "uri"

opts = {
  url: ENV.fetch("OXIDOCKET_URL", "http://localhost:8080"),
  user: ENV.fetch("OXIDOCKET_ADMIN_USER", "admin"),
  password: ENV.fetch("OXIDOCKET_ADMIN_PASSWORD", "change-me-please"),
  bulk: 1200,
  live: false,
  backdate_db: nil,
}
OptionParser.new do |o|
  o.on("--url URL") { |v| opts[:url] = v }
  o.on("--user USER") { |v| opts[:user] = v }
  o.on("--password PASSWORD") { |v| opts[:password] = v }
  o.on("--bulk N", Integer) { |v| opts[:bulk] = v }
  o.on("--live") { opts[:live] = true }
  o.on("--backdate-db URL") { |v| opts[:backdate_db] = v }
end.parse!

DEMO_PASSWORD = "demo-password-123"

# A tiny API client with a cookie session.
class Api
  class Error < StandardError
    attr_reader :status, :body

    def initialize(status, body)
      @status = status
      @body = body
      super("HTTP #{status}: #{body}")
    end
  end

  def initialize(base)
    @uri = URI(base)
    @http = Net::HTTP.start(@uri.host, @uri.port, use_ssl: @uri.scheme == "https")
    @cookie = nil
  end

  def login(username, password)
    post("/auth/login", { username: username, password: password })
    self
  end

  %w[get post patch put delete].each do |verb|
    define_method(verb) { |path, body = nil| request(verb.upcase, path, body) }
  end

  # Every item of a paged list.
  def list(path)
    items = []
    cursor = nil
    loop do
      sep = path.include?("?") ? "&" : "?"
      page = get(cursor ? "#{path}#{sep}cursor=#{URI.encode_www_form_component(cursor)}" : path)
      return page if page.is_a?(Array)

      items.concat(page["items"])
      cursor = page["next_cursor"]
      break unless cursor
    end
    items
  end

  private

  def request(method, path, body)
    req = Net::HTTPGenericRequest.new(method, !body.nil?, true, "/api/v1#{path}")
    req["Accept"] = "application/json"
    req["X-Requested-With"] = "oxidocket"
    req["Cookie"] = @cookie if @cookie
    if body
      req["Content-Type"] = "application/json"
      req.body = JSON.generate(body)
    end
    res = @http.request(req)
    if (set = res.get_fields("set-cookie"))
      session = set.map { |c| c.split(";").first }.find { |c| c.start_with?("oxidocket_session=") }
      @cookie = session if session
    end
    data = res.body.nil? || res.body.empty? ? nil : JSON.parse(res.body)
    raise Error.new(res.code.to_i, data) unless res.is_a?(Net::HTTPSuccess)

    data
  end
end

PEOPLE = [
  %w[ada Ada\ Lovelace], %w[grace Grace\ Hopper], %w[linus Linus\ Pauling], %w[margaret Margaret\ Hamilton],
  %w[alan Alan\ Turing], %w[katherine Katherine\ Johnson], %w[edsger Edsger\ Dijkstra], %w[barbara Barbara\ Liskov],
  %w[ken Ken\ Thompson], %w[radia Radia\ Perlman],
].freeze

AREAS = %w[auth api ui billing search mobile infra docs perf security].freeze
VERBS = ["Fix", "Improve", "Add", "Remove", "Refactor", "Investigate", "Document", "Speed up", "Harden", "Polish"].freeze
THINGS = [
  "login redirect after SSO", "CSV export of invoices", "dark theme contrast on charts", "rate limiting on the public API",
  "password reset email copy", "search results ranking", "board drag and drop on touch", "webhook retries",
  "audit log filters", "project archive flow", "keyboard shortcuts help", "timezone handling in due dates",
  "avatar upload size limit", "session expiry warning", "issue key parsing", "bulk edit of labels",
  "notification digest", "SAML metadata refresh", "LDAP group sync", "N+1 queries on the board",
  "empty states", "onboarding checklist", "import from Jira", "attachment previews", "markdown tables",
].freeze

def summary_for(i)
  "#{VERBS[i % VERBS.size]} #{THINGS[(i * 7) % THINGS.size]}"
end

DESCRIPTION = <<~MD
  ## Context
  Customers report that this is **slower than it should be**, especially on large projects.
  See the [performance dashboard](https://example.com/dashboards/perf) for numbers.

  ## Acceptance criteria
  - [x] Reproduce on a project with 1,000+ issues
  - [ ] p95 under 200 ms
  - [ ] Regression test

  ```sql
  SELECT count(*) FROM issues WHERE project_id = $1;
  ```

  | Environment | p50 | p95 |
  |---|---|---|
  | staging | 80 ms | 410 ms |
  | production | 95 ms | 520 ms |
MD

# Markdown that a careless renderer would turn into script execution. The UI
# must show it inertly.
XSS_DESCRIPTION = <<~MD
  This issue tests that Markdown is rendered safely. None of these should run:

  <script>alert('script tag')</script>
  <img src=x onerror="alert('img onerror')">
  [javascript link](javascript:alert('link'))
  [entity link](&#106;avascript:alert('entity'))
  ![data image](data:image/svg+xml,<svg onload=alert('svg')>)
  <a href="javascript:alert('raw anchor')">raw anchor</a>
  <iframe src="https://example.com"></iframe>

  A normal [safe link](https://example.com) still works.
MD

COMMENTS = [
  "I can reproduce this on staging. Looks like it started after the last deploy.",
  "Taking a look now. Probably the same root cause as the session bug.",
  "Pushed a fix to a branch, could someone **review** it?\n\n```diff\n- let limit = 50;\n+ let limit = 200;\n```",
  "Confirmed fixed on staging :tada:",
  "Can we split this into smaller pieces? The scope keeps growing.",
  "Customer says this is blocking their rollout, bumping priority.",
].freeze

api = Api.new(opts[:url]).login(opts[:user], opts[:password])
me = api.get("/me")
puts "Signed in as #{me['username']} at #{opts[:url]}"

# ---- people
existing = api.list("/users?limit=200").to_h { |u| [u["username"], u] }
users = PEOPLE.map do |username, name|
  existing[username] || api.post("/users", { username: username, display_name: name, email: "#{username}@example.com", password: DEMO_PASSWORD })
end
puts "People: #{users.map { |u| u['username'] }.join(', ')} (password #{DEMO_PASSWORD})"

# ---- projects
def ensure_project(api, key, name, description, color, visibility: "private")
  api.get("/projects/#{key}")
rescue Api::Error => e
  raise unless e.status == 404

  api.post("/projects", { key: key, name: name, description: description, color: color, visibility: visibility })
end

def add_members(api, key, users, roles)
  current = api.get("/projects/#{key}/members").map { |m| m["user"]["id"] }
  users.each_with_index do |u, i|
    next if current.include?(u["id"])

    api.post("/projects/#{key}/members", { user_id: u["id"], role: roles[i % roles.size] })
  end
end

oxi = ensure_project(api, "OXI", "OxiDocket", "The project tracker itself: API, web UI and operations.", "#3fb889", visibility: "internal")
mob = ensure_project(api, "MOB", "Mobile app", "iOS and Android clients.", "#4f8fd8")
load = ensure_project(api, "LOAD", "Load test", "Lots of issues, for checking that lists stay fast.", "#d9894a")
add_members(api, "OXI", users, %w[member member admin member viewer])
add_members(api, "MOB", users.first(6), %w[member admin member])
add_members(api, "LOAD", users.first(4), %w[member])

def meta(api, key)
  {
    statuses: api.get("/projects/#{key}/statuses"),
    types: api.get("/projects/#{key}/issue-types").to_h { |t| [t["name"], t] },
    members: api.get("/projects/#{key}/members").reject { |m| m["role"] == "viewer" }.map { |m| m["user"] },
  }
end

def empty?(api, key)
  api.get("/projects/#{key}/issues?limit=1")["items"].empty?
end

PRIORITIES = %w[lowest low medium medium medium high high highest].freeze

def make_issue(api, key, m, i, extra = {})
  type = extra.delete(:type) || (i % 5 == 0 ? "Bug" : i.even? ? "Story" : "Task")
  body = {
    summary: summary_for(i),
    type_id: m[:types][type]["id"],
    status_id: m[:statuses][(i * 3) % m[:statuses].size]["id"],
    priority: PRIORITIES[(i * 5) % PRIORITIES.size],
    assignee_id: (i % 4).zero? ? nil : m[:members][i % m[:members].size]["id"],
    labels: [AREAS[i % AREAS.size], (i % 3).zero? ? AREAS[(i + 4) % AREAS.size] : nil].compact.uniq,
    due_date: (i % 6).zero? ? (Date.today + (i % 30) - 5).iso8601 : nil,
    estimate: [1, 2, 3, 5, 8, nil][i % 6],
  }.merge(extra).compact
  api.post("/projects/#{key}/issues", body)
end

require "date"

if empty?(api, "OXI")
  m = meta(api, "OXI")
  epics = ["Realtime collaboration", "Enterprise sign-in", "Lightning-fast lists"].each_with_index.map do |name, i|
    make_issue(api, "OXI", m, i, type: "Epic", summary: name, description: "Everything needed for **#{name.downcase}**.")
  end
  stories = []
  60.times do |i|
    parent = epics[i % epics.size]
    # Stories start in To Do (a few already in progress): cycle time then
    # measures the work done in the sprints, as on a real team.
    status = m[:statuses].find { |s| s["name"] == ((i % 5).zero? ? "In Progress" : "To Do") }
    issue = make_issue(api, "OXI", m, i + 3, parent: i < 30 ? parent["key"] : nil, status_id: status["id"], description: (i % 4).zero? ? DESCRIPTION : "")
    stories << issue
  end
  stories.first(8).each_with_index do |s, i|
    next unless s["type"]["name"] == "Story"

    2.times { |k| make_issue(api, "OXI", m, 100 + (i * 2) + k, type: "Sub-task", parent: s["key"]) }
  end
  make_issue(api, "OXI", m, 999, type: "Bug", summary: "Markdown sanitizer test: none of this should run", description: XSS_DESCRIPTION, labels: ["security"])

  # Conversation and links, written by different people.
  sessions = users.first(5).to_h { |u| [u["id"], Api.new(opts[:url]).login(u["username"], DEMO_PASSWORD)] }
  stories.first(20).each_with_index do |s, i|
    (i % 4 + 1).times do |k|
      author = m[:members][(i + k) % m[:members].size]
      client = sessions[author["id"]] || api
      client.post("/issues/#{s['key']}/comments", { body: COMMENTS[(i + k) % COMMENTS.size] })
    rescue Api::Error
      api.post("/issues/#{s['key']}/comments", { body: COMMENTS[(i + k) % COMMENTS.size] })
    end
  end
  stories.each_slice(2).first(10).each_with_index do |(a, b), i|
    next unless b

    api.post("/issues/#{a['key']}/links", { kind: %w[blocks relates_to duplicates][i % 3], issue: b["key"] })
  end
  # Some history: move a few issues along.
  stories.first(12).each_with_index do |s, i|
    api.patch("/issues/#{s['key']}", { status_id: m[:statuses][(i % (m[:statuses].size - 1)) + 1]["id"], priority: PRIORITIES[i % PRIORITIES.size] })
  end
  puts "OXI: #{api.get('/projects/OXI/issues?limit=200')['items'].size}+ issues"
end

if empty?(api, "MOB")
  m = meta(api, "MOB")
  25.times { |i| make_issue(api, "MOB", m, i + 40) }
  puts "MOB: 25 issues"
end

if empty?(api, "LOAD")
  m = meta(api, "LOAD")
  started = Time.now
  opts[:bulk].times do |i|
    make_issue(api, "LOAD", m, i)
    print "\rLOAD: #{i + 1}/#{opts[:bulk]}" if ((i + 1) % 50).zero?
  end
  puts "\nLOAD: #{opts[:bulk]} issues in #{(Time.now - started).round(1)}s"
end

# ---- boards and sprints
def statuses_by_name(api, key)
  api.get("/projects/#{key}/statuses").to_h { |s| [s["name"], s["id"]] }
end

def ensure_board(api, key, body)
  api.get("/projects/#{key}/boards").find { |b| b["name"] == body[:name] } || api.post("/projects/#{key}/boards", body)
end

def kanban_columns(st)
  [
    { name: "To Do", status_ids: [st["To Do"]] },
    { name: "In Progress", status_ids: [st["In Progress"]], max_wip: 6 },
    { name: "In Review", status_ids: [st["In Review"]], max_wip: 3, enforce: "hard" },
    { name: "Done", status_ids: [st["Done"]] },
  ]
end

st = statuses_by_name(api, "OXI")
ensure_board(api, "OXI", { name: "OXI Kanban", kind: "kanban", columns: kanban_columns(st), swimlanes: "none", hide_done_after_days: 30 })
scrum = ensure_board(api, "OXI", { name: "OXI Sprints", kind: "scrum", swimlanes: "none" })
ensure_board(api, "MOB", { name: "MOB Team", kind: "kanban", columns: kanban_columns(statuses_by_name(api, "MOB")), swimlanes: "assignee" })
ensure_board(api, "LOAD", { name: "LOAD Flow", kind: "kanban", swimlanes: "none" })

SPRINT_GOALS = [
  "Ship realtime presence on issues",
  "Single sign-on for the first enterprise customer",
  "Lists stay fast at 20,000 issues",
  "Polish: empty states, keyboard help and dark theme contrast",
  "Boards: drag and drop for everyone",
  "Reports that teams actually read",
].freeze

if api.get("/boards/#{scrum['id']}/sprints").empty?
  backlog = api.list("/projects/OXI/issues?limit=200").reject { |i| %w[Epic Sub-task].include?(i["type"]["name"]) }
  backlog = backlog.select { |i| i["status"]["category"] != "done" }
  # Four closed sprints, the active one and one planned.
  6.times do |n|
    # Two-week sprints; the active one (n = 4) is halfway through.
    start = Date.today - 63 + (n * 14)
    sprint = api.post("/boards/#{scrum['id']}/sprints", {
      name: "Sprint #{n + 1}", goal: SPRINT_GOALS[n], start_date: start.iso8601, end_date: (start + 13).iso8601,
    })
    picked = backlog.shift(7 + (n % 3))
    api.post("/sprints/#{sprint['id']}/issues", { issues: picked.map { |i| i["key"] } }) unless picked.empty?
    next if n == 5

    api.post("/sprints/#{sprint['id']}/start", {})
    next if n == 4

    # Finish most of it; the rest carries over to the backlog.
    # Work starts (In Progress) before it is done, so cycle times are real.
    picked.each { |issue| api.patch("/issues/#{issue['key']}", { status_id: st["In Progress"] }) }
    picked.each_with_index do |issue, i|
      api.patch("/issues/#{issue['key']}", { status_id: st["Done"] }) unless i % 4 == 3
    end
    api.post("/sprints/#{sprint['id']}/complete", { move_incomplete_to: "backlog" })
  end
  puts "OXI Sprints: 4 closed sprints, 1 active, 1 planned"
end

# Spread the scrum board's seeded history over the sprints' planned dates
# (see --backdate-db above): a piecewise-linear map from when things really
# happened (seconds apart) to when the sprints say they happened. Order is
# kept, so every report stays consistent. Runs once: anchors only exist
# while the sprints still carry their seed-time stamps.
BACKDATE_SQL = <<~SQL
  BEGIN;
  CREATE TEMP TABLE anchors (r timestamptz PRIMARY KEY, f timestamptz NOT NULL) ON COMMIT DROP;
  INSERT INTO anchors
    SELECT started_at, (start_date + time '09:00') AT TIME ZONE 'UTC' FROM sprints
     WHERE board_id = :'board' AND started_at IS NOT NULL AND started_at > (start_date + 2)::timestamptz;
  INSERT INTO anchors
    SELECT completed_at, (end_date + time '17:00') AT TIME ZONE 'UTC' FROM sprints
     WHERE board_id = :'board' AND completed_at IS NOT NULL AND completed_at > (end_date + 2)::timestamptz;
  -- Already spread (no seed-time sprint stamps left): nothing to map.
  INSERT INTO anchors
    SELECT min(i.created_at) - interval '1 second', now() - interval '75 days'
      FROM issues i JOIN projects p ON p.id = i.project_id
     WHERE p.key = 'OXI' HAVING EXISTS (SELECT 1 FROM anchors);
  INSERT INTO anchors SELECT now(), now() WHERE EXISTS (SELECT 1 FROM anchors) ON CONFLICT DO NOTHING;
  CREATE FUNCTION pg_temp.warp(t timestamptz) RETURNS timestamptz LANGUAGE sql STABLE AS $$
    SELECT COALESCE(
      (SELECT p.f + (n.f - p.f) * (extract(epoch FROM t - p.r) / extract(epoch FROM n.r - p.r))
         FROM (SELECT * FROM anchors WHERE r <= t ORDER BY r DESC LIMIT 1) p,
              (SELECT * FROM anchors WHERE r > t ORDER BY r LIMIT 1) n),
      t)
  $$;
  UPDATE issue_history h SET at = pg_temp.warp(h.at)
    FROM issues i JOIN projects p ON p.id = i.project_id
   WHERE h.issue_id = i.id AND p.key = 'OXI';
  UPDATE issues i SET created_at = pg_temp.warp(i.created_at), updated_at = pg_temp.warp(i.updated_at),
                      resolved_at = pg_temp.warp(i.resolved_at)
    FROM projects p WHERE p.id = i.project_id AND p.key = 'OXI';
  UPDATE sprints SET created_at = pg_temp.warp(created_at), started_at = pg_temp.warp(started_at),
                     completed_at = pg_temp.warp(completed_at)
   WHERE board_id = :'board';
  COMMIT;
SQL

if opts[:backdate_db]
  require "open3"
  out, status = Open3.capture2e("psql", opts[:backdate_db], "-q", "-v", "ON_ERROR_STOP=1", "-v", "board=#{scrum['id']}", stdin_data: BACKDATE_SQL)
  abort("Backdating failed:\n#{out}") unless status.success?
  puts "OXI Sprints: history spread over the sprints' dates"
end

puts "Done. Sign in as #{opts[:user]}, or as any demo person with #{DEMO_PASSWORD}."

exit unless opts[:live]

# ---- live mode: other people keep working
m = meta(api, "OXI")
issues = api.list("/projects/OXI/issues?limit=200")
actors = users.first(4).map { |u| Api.new(opts[:url]).login(u["username"], DEMO_PASSWORD) }
puts "Live mode: changing OXI issues as #{users.first(4).map { |u| u['display_name'] }.join(', ')}. Ctrl-C to stop."
n = 0
loop do
  n += 1
  issue = issues.sample
  actor = actors.sample
  begin
    case n % 4
    when 0 then actor.patch("/issues/#{issue['key']}", { priority: PRIORITIES.sample })
    when 1 then actor.patch("/issues/#{issue['key']}", { status_id: m[:statuses].sample["id"] })
    when 2 then actor.post("/issues/#{issue['key']}/comments", { body: COMMENTS.sample })
    else actor.patch("/issues/#{issue['key']}", { add_labels: [AREAS.sample] })
    end
    puts "#{Time.now.strftime('%T')} changed #{issue['key']}"
  rescue Api::Error => e
    puts "#{issue['key']}: #{e.message}"
  end
  sleep 4
end
