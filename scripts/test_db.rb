#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# A private PostgreSQL for tests, one per checkout. sqlx names each per-test
# database after the test path, so two checkouts (worktrees, agents, CI-like
# parallel runs) that share one server collide on `CREATE DATABASE` and fail
# at random. This starts a Podman (or Docker) container on a port derived from
# this checkout's path, so parallel checkouts never share a server.
#
#   ruby scripts/test_db.rb up      # start (idempotent), wait until ready, print the URL
#   ruby scripts/test_db.rb url     # print the URL
#   ruby scripts/test_db.rb env     # print `export DATABASE_URL=...` (eval "$(... env)")
#   ruby scripts/test_db.rb down    # remove the container and its data
#
#   eval "$(ruby scripts/test_db.rb env)" && ruby scripts/check.rb
#
# Env: TEST_DB_PORT overrides the derived port; CONTAINER_ENGINE picks
# podman (the default if installed) or docker.

require "digest"

ROOT = File.expand_path("..", __dir__)
KEY = Digest::SHA256.hexdigest(ROOT)
NAME = "oxidocket-testdb-#{KEY[0, 10]}"
# 56000..56999: above the usual dev ports. On macOS this is inside the ephemeral
# range, so the URL names 127.0.0.1: `localhost` can also mean ::1, where nothing
# listens and a connection can, rarely, reach itself.
PORT = Integer(ENV.fetch("TEST_DB_PORT", (56_000 + (KEY[0, 8].to_i(16) % 1000)).to_s))
IMAGE = "docker.io/library/postgres:17-alpine@sha256:" \
        "f9cf3e1f0066f0eb0c48707d864f0ac5941e9ff454a072077d97a4d278d07d73"
URL = "postgres://oxidocket:oxidocket@127.0.0.1:#{PORT}/oxidocket"
ENGINE = ENV.fetch("CONTAINER_ENGINE") { system("command -v podman >/dev/null") ? "podman" : "docker" }

def running?
  `#{ENGINE} inspect -f '{{.State.Running}}' #{NAME} 2>/dev/null`.strip == "true"
end

def ready?
  system(ENGINE, "exec", NAME, "pg_isready", "-U", "oxidocket", "-d", "oxidocket", "-q",
         out: File::NULL, err: File::NULL)
end

def up
  unless running?
    system(ENGINE, "rm", "-f", NAME, out: File::NULL, err: File::NULL)
    # Throwaway test data: no fsync, tmpfs storage, plenty of connections for
    # parallel tests.
    ok = system(ENGINE, "run", "-d", "--name", NAME,
                "-e", "POSTGRES_USER=oxidocket", "-e", "POSTGRES_PASSWORD=oxidocket",
                "-e", "POSTGRES_DB=oxidocket", "-p", "127.0.0.1:#{PORT}:5432",
                "--tmpfs", "/var/lib/postgresql/data", IMAGE,
                "-c", "fsync=off", "-c", "synchronous_commit=off", "-c", "max_connections=300",
                out: File::NULL)
    abort "failed to start #{NAME} (is port #{PORT} free? set TEST_DB_PORT)" unless ok
  end
  # pg_isready can succeed during the image's init restart; require two in a row.
  ready = 60.times.any? { sleep 1; ready? && sleep(1) && ready? }
  abort "#{NAME} did not become ready" unless ready
  warn "#{NAME} ready on port #{PORT}"
end

case ARGV.first
when "up" then up; puts URL
when "url" then puts URL
when "env" then puts "export DATABASE_URL=#{URL}"
when "down" then system(ENGINE, "rm", "-f", NAME, out: File::NULL)
else abort "usage: ruby scripts/test_db.rb up|url|env|down"
end
