#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Dependency age gate: every crate in Cargo.lock, every package in the UI's
# package-lock.json and every container image pinned by digest must be at least
# MIN_AGE_DAYS old. For crates and packages the publish date counts, for images
# the build date (see PinnedImages::Repository#built_at).
#
#   ruby scripts/age_gate.rb            # check, exit 1 on violations
#   ruby scripts/age_gate.rb --fix      # also downgrade violating crates
#                                       # to the newest version that passes
#
# Env: AGE_GATE_DAYS (default 7), AGE_GATE_NOW (ISO date, for testing).

require "json"
require "net/http"
require "time"
require "uri"
require "fileutils"
require_relative "pinned_images"

ROOT = File.expand_path("..", __dir__)
MIN_AGE_DAYS = Integer(ENV.fetch("AGE_GATE_DAYS", "7"))
NOW = ENV["AGE_GATE_NOW"] ? Time.parse(ENV["AGE_GATE_NOW"]) : Time.now.utc
CUTOFF = NOW - (MIN_AGE_DAYS * 86_400)
USER_AGENT = "oxidocket-age-gate (+https://github.com/oxidocket)"
CACHE_PATH = File.join(ROOT, "target", "age-gate-cache.json")

# Minimal HTTP JSON fetcher with an on-disk cache. Publish dates never change,
# but a package's document gains new versions: a cached document is reused
# only while it has what the block asks for, otherwise it is fetched again.
class Registry
  def initialize(path = CACHE_PATH)
    @path = path
    @cache = File.exist?(path) ? JSON.parse(File.read(path)) : {}
  end

  def get_json(url, &has)
    cached = @cache[url]
    return cached if cached && (has.nil? || has.call(cached))

    @cache[url] = fetch(url)
  end

  # A value that never changes, computed only once.
  def remember(key) = @cache[key] ||= yield

  def fetch(url)
    uri = URI(url)
    res = Net::HTTP.start(uri.host, uri.port, use_ssl: true, open_timeout: 15, read_timeout: 30) do |http|
      req = Net::HTTP::Get.new(uri)
      req["User-Agent"] = USER_AGENT
      req["Accept"] = "application/json"
      http.request(req)
    end
    raise "GET #{url} -> #{res.code}" unless res.is_a?(Net::HTTPSuccess)

    sleep 0.05 # be polite to crates.io
    JSON.parse(res.body)
  end

  def save
    FileUtils.mkdir_p(File.dirname(@path))
    File.write(@path, JSON.generate(@cache))
  end
end

Violation = Struct.new(:ecosystem, :name, :version, :published, :suggestion)

def cargo_packages
  lock = File.join(ROOT, "Cargo.lock")
  return [] unless File.exist?(lock)

  File.read(lock).split("[[package]]").drop(1).filter_map do |block|
    next unless block.include?('source = "registry+')

    name = block[/^name = "([^"]+)"/, 1]
    version = block[/^version = "([^"]+)"/, 1]
    [name, version]
  end
end

def crate_versions(reg, name, version)
  reg.get_json("https://crates.io/api/v1/crates/#{name}/versions") do |doc|
    doc["versions"].any? { |v| v["num"] == version }
  end["versions"]
end

# Cargo's caret semantics: 1.x.y ~ 1.*, 0.x.y ~ 0.x.*, 0.0.z ~ 0.0.z
def semver_compatible?(candidate, current)
  a = candidate.split(".")
  b = current.split(".")
  return a[0] == b[0] unless b[0] == "0"
  return a[0..1] == b[0..1] unless b[1] == "0"

  a[0..2] == b[0..2]
end

def check_cargo(reg)
  cargo_packages.filter_map do |name, version|
    versions = crate_versions(reg, name, version)
    info = versions.find { |v| v["num"] == version } or raise "crate #{name}@#{version} not found"
    published = Time.parse(info["created_at"])
    next if published <= CUTOFF

    ok = versions.select do |v|
      !v["yanked"] && Time.parse(v["created_at"]) <= CUTOFF && !v["num"].include?("-") &&
        semver_compatible?(v["num"], version)
    end
    best = ok.max_by { |v| Gem::Version.new(v["num"].split("+").first) } # "+build" metadata is not ordered
    Violation.new("cargo", name, version, published, best && best["num"])
  end
end

def npm_lockfiles
  Dir.glob(File.join(ROOT, "{ui,web,frontend}", "package-lock.json"))
end

def check_npm(reg)
  npm_lockfiles.flat_map do |lockfile|
    packages = JSON.parse(File.read(lockfile)).fetch("packages", {})
    packages.filter_map do |path, meta|
      next if path.empty? || meta["link"] || !meta["version"]

      name = meta["name"] || path.split("node_modules/").last
      doc = reg.get_json("https://registry.npmjs.org/#{name.sub('/', '%2F')}") { |d| d.dig("time", meta["version"]) }
      stamp = doc.dig("time", meta["version"]) or raise "npm #{name}@#{meta['version']} has no publish time"
      published = Time.parse(stamp)
      next if published <= CUTOFF

      Violation.new("npm", name, meta["version"], published, nil)
    end
  end
end

# Asks about all images at once, because each needs several requests in a row.
def check_images(reg, refs = PinnedImages.refs(ROOT))
  refs.map do |ref|
    Thread.new do
      reg.remember(ref.to_s) { PinnedImages::Repository.new(ref.name).built_at(ref.digest).utc.iso8601 }
    end
  end.map(&:value).zip(refs).filter_map do |built, ref|
    built = Time.parse(built)
    Violation.new("image", ref.to_s, nil, built, nil) if built > CUTOFF
  end
end

def fix_cargo(violations)
  violations.select { |v| v.ecosystem == "cargo" && v.suggestion }.each do |v|
    cmd = ["cargo", "update", "-p", "#{v.name}@#{v.version}", "--precise", v.suggestion]
    puts "  $ #{cmd.join(' ')}"
    system(*cmd, chdir: ROOT) or warn "  (failed; a dependent may require the newer version)"
  end
end

if $PROGRAM_NAME == __FILE__
  reg = Registry.new
  fix = ARGV.include?("--fix")
  violations = []
  begin
    violations = check_cargo(reg) + check_npm(reg) + check_images(reg)
  ensure
    reg.save
  end

  puts "Age gate: cutoff #{CUTOFF.utc.iso8601} (#{MIN_AGE_DAYS} days)"
  if violations.empty?
    puts "OK: #{cargo_packages.size} crates, all npm packages and #{PinnedImages.refs(ROOT).size} images are old enough."
    exit 0
  end

  violations.each do |v|
    hint = v.suggestion ? " -> try #{v.suggestion}" : ""
    puts "TOO NEW: #{v.ecosystem} #{[v.name, v.version].compact.join('@')} published #{v.published.utc.iso8601}#{hint}"
  end
  fix_cargo(violations) if fix
  exit 1
end
