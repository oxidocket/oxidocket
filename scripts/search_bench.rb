#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Search benchmark: seeds realistic issues into a running OxiDocket and
# reports p50/p95 latencies of the search endpoints, as a non-admin member of
# several projects (one private project is hidden from them).
#
#   ruby scripts/search_bench.rb setup                # users and projects
#   ruby scripts/search_bench.rb seed 10000           # add issues (psql)
#   ruby scripts/search_bench.rb bench                # measure
#
# Environment: BASE (default http://127.0.0.1:8108), ADMIN_PASSWORD (the
# bootstrap admin's), DB (psql connection string of the same database).

require "json"
require "net/http"
require "uri"

BASE = ENV.fetch("BASE", "http://127.0.0.1:8108")
DB = ENV.fetch("DB", "postgres://oxidocket:oxidocket@localhost/oxidocket_search")
SEED = File.expand_path("../crates/oxidocket/tests/fixtures/search_seed.sql", __dir__)
MEMBER = "bench_member"
MEMBER_PASSWORD = "bench-member-password-1"

class Client
  def initialize(cookie = nil)
    @http = Net::HTTP.new(URI(BASE).host, URI(BASE).port)
    @http.start
    @cookie = cookie
  end

  def login(username, password)
    res = request(:post, "/api/v1/auth/login", { username: username, password: password })
    raise "login failed: #{res.body}" unless res.code == "200"
    @cookie = res["set-cookie"][/oxidocket_session=[^;]+/]
    self
  end

  def request(method, path, body = nil)
    klass = { get: Net::HTTP::Get, post: Net::HTTP::Post, patch: Net::HTTP::Patch }.fetch(method)
    req = klass.new("/api/v1#{path}".sub("/api/v1/api/v1", "/api/v1"))
    req["Cookie"] = @cookie if @cookie
    req["X-Requested-With"] = "oxidocket"
    if body
      req["Content-Type"] = "application/json"
      req.body = JSON.generate(body)
    end
    @http.request(req)
  end

  def call(method, path, body = nil)
    res = request(method, path, body)
    raise "#{method} #{path}: #{res.code} #{res.body}" unless res.code.start_with?("2")
    res.body.empty? ? nil : JSON.parse(res.body)
  end
end

def admin
  Client.new.login("admin", ENV.fetch("ADMIN_PASSWORD"))
end

def setup
  a = admin
  users = %w[bench_member bench_alice bench_bob bench_carol].to_h do |name|
    password = name == MEMBER ? MEMBER_PASSWORD : "bench-password-#{name}"
    user = a.call(:post, "/users", { username: name, email: "#{name}@example.com", display_name: name.split("_").last.capitalize, password: password })
    [name, user["id"]]
  end
  %w[WEB API MOB OPS SEC].each do |key|
    a.call(:post, "/projects", { key: key, name: "#{key} project" })
    next if key == "SEC" # hidden from the benchmark user

    users.each_value { |id| a.call(:post, "/projects/#{key}/members", { user_id: id, role: "member" }) }
  end
  puts "created #{users.size} users and 5 projects"
end

def seed(count)
  sql = File.read(SEED).split("-- split").map(&:strip)
  sql[0] = sql[0].gsub("$1::int", count.to_i.to_s)
  sql.each do |statement|
    ok = IO.popen(["psql", DB, "-v", "ON_ERROR_STOP=1", "-q", "-c", statement], &:read)
    abort "seed failed" unless $?.success?
    print ok
  end
  total = IO.popen(["psql", DB, "-tAc", "SELECT count(*) FROM issues"], &:read).strip
  puts "issues: #{total}"
end

def percentile(sorted, p)
  sorted[[(sorted.size * p).ceil - 1, 0].max]
end

def time
  t = Process.clock_gettime(Process::CLOCK_MONOTONIC)
  yield
  (Process.clock_gettime(Process::CLOCK_MONOTONIC) - t) * 1000
end

CASES = [
  ["OQL: empty (newest first)", :post, "/search/issues", { oql: "" }],
  ["OQL: assignee = me() AND status != Done", :post, "/search/issues", { oql: "assignee = me() AND category != done ORDER BY priority DESC" }],
  ["OQL: project + label + priority", :post, "/search/issues", { oql: "project = WEB AND label IN (security, perf) AND priority >= high" }],
  ["OQL: text ~ \"invoice stale\"", :post, "/search/issues", { oql: "text ~ \"invoice stale\"" }],
  ["OQL: summary ~ \"memory\" ORDER BY due", :post, "/search/issues", { oql: "summary ~ memory ORDER BY due, key" }],
  ["OQL: created >= -7d ORDER BY assignee, updated DESC", :post, "/search/issues", { oql: "created >= -7d ORDER BY assignee, updated DESC" }],
  ["OQL: page 2 (cursor) ORDER BY priority, estimate DESC", :page2, "/search/issues", { oql: "ORDER BY priority, estimate DESC" }],
  ["Quick: issue key", :get, "/search?q=WEB-42", nil],
  ["Quick: two words", :get, "/search?q=invoice%20stale", nil],
  ["Quick: one word", :get, "/search?q=deadlocks", nil],
  ["Suggest: status values", :get, "/search/suggest?oql=status%20%3D%20in", nil],
  ["Suggest: label values", :get, "/search/suggest?oql=label%20%3D%20se", nil],
  ["Suggest: fields", :get, "/search/suggest?oql=sta", nil],
].freeze

def bench(runs = 40)
  # BENCH_AS=admin measures a caller who sees every project (trigram indexes).
  c = ENV["BENCH_AS"] == "admin" ? admin : Client.new.login(MEMBER, MEMBER_PASSWORD)
  puts "as #{ENV.fetch("BENCH_AS", MEMBER)}"
  total = IO.popen(["psql", DB, "-tAc", "SELECT count(*) FROM issues"], &:read).strip
  puts "#{total} issues; #{runs} runs per case (after 3 warm-up runs); milliseconds"
  puts format("%-55s %8s %8s", "case", "p50", "p95")
  CASES.each do |name, method, path, body|
    run = lambda do
      if method == :page2
        first = c.call(:post, path, body.merge(limit: 50))
        c.call(:post, path, body.merge(limit: 50, cursor: first["next_cursor"]))
      else
        c.call(method, path, body)
      end
    end
    3.times { run.call }
    samples = Array.new(runs) do
      if method == :page2
        first = c.call(:post, path, body.merge(limit: 50))
        time { c.call(:post, path, body.merge(limit: 50, cursor: first["next_cursor"])) }
      else
        time { run.call }
      end
    end.sort
    puts format("%-55s %8.1f %8.1f", name, percentile(samples, 0.5), percentile(samples, 0.95))
  end
end

case ARGV[0]
when "setup" then setup
when "seed" then seed(ARGV.fetch(1))
when "bench" then bench
else abort "usage: search_bench.rb setup | seed N | bench"
end
