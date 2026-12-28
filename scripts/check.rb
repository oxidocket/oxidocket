#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# The quality gate. Every change must pass this before it is committed/merged.
#   ruby scripts/check.rb          # everything
#   ruby scripts/check.rb --fast   # skip the UI, the age gate and the chart
#
# CI runs it in parts, side by side. Together they are everything:
#   ruby scripts/check.rb --server-tests 1/2       # the first half of the server tests
#   ruby scripts/check.rb --server-tests 2/2       # the other half
#   ruby scripts/check.rb --without-server-tests   # all other steps

require "json"
require "open3"
require "optparse"

module Check
  ROOT = File.expand_path("..", __dir__)

  module_function

  def options(args)
    chosen = {}
    rest = OptionParser.new do |o|
      o.on("--fast") { chosen[:fast] = true }
      o.on("--without-server-tests") { chosen[:without_server_tests] = true }
      o.on("--server-tests PART", %r{\A[1-9]\d*/[1-9]\d*\z}) { |part| chosen[:part] = part.split("/").map(&:to_i) }
    end.parse(args)
    raise OptionParser::InvalidArgument, rest.join(" ") if rest.any?
    raise OptionParser::InvalidArgument, "there is no such part" if chosen[:part] && chosen[:part][0] > chosen[:part][1]
    raise OptionParser::InvalidArgument, "choose one part" if chosen[:part] && chosen[:without_server_tests]

    chosen
  end

  # The steps as pairs of a name and a command. `stale`: the packages of the UI
  # must be installed first.
  def steps(options, files:, helm:, ci:, stale:)
    tests = server_tests(options[:part], files).map { |command| ["rust tests", command] }
    return tests if options[:part]

    [
      ["check tests", "ruby scripts/check_test.rb"],
      ["spdx tests", "ruby scripts/spdx_test.rb"],
      ["age gate tests", "ruby scripts/age_gate_test.rb"],
      ["key hash tests", "ruby scripts/hash_api_key_test.rb"],
      ["build cleaning tests", "ruby scripts/clean_builds_test.rb"],
      ["spdx headers", "ruby scripts/spdx.rb"],
      ["yaml", "ruby scripts/yaml_check.rb"],
      ["rustfmt", "cargo fmt --all --check"],
      ["clippy", "cargo clippy --all-targets --locked -- -D warnings"],
      *(tests unless options[:without_server_tests]),
      *(slow_steps(helm:, ci:, stale:) unless options[:fast]),
    ]
  end

  def slow_steps(helm:, ci:, stale:)
    [
      (["ui install", "npm ci --prefix ui --no-audit --no-fund"] if stale),
      ["ui tests", "npm test --prefix ui -- --passWithNoTests"],
      ["ui build", "npm run build --prefix ui"],
      # CI has a job for each of these. The chart needs the pinned helm: the
      # runner's preinstalled one renders slightly differently.
      (["age gate", "ruby scripts/age_gate.rb"] unless ci),
      (["chart", "ruby deploy/scripts/chart.rb check"] if helm && !ci),
    ].compact
  end

  # Part `n` of `of` gets every `of`-th file by name: files with similar names
  # take about as long. The first part also gets the tests inside the crates.
  def server_tests(part, files)
    return ["cargo test --locked"] unless part

    n, of = part
    mine = files.sort.each_slice(of).filter_map { |slice| slice[n - 1] }.map { |file| "--test #{file}" }
    mine.unshift("--lib", "--bins", "--examples") if n == 1
    commands = []
    commands << "cargo test --locked #{mine.join(' ')}" if mine.any?
    commands << "cargo test --locked --doc" if n == 1
    commands
  end

  def test_files
    out, status = Open3.capture2("cargo", "metadata", "--no-deps", "--locked", "--format-version", "1", chdir: ROOT)
    abort "cargo metadata failed" unless status.success?
    targets = JSON.parse(out).fetch("packages").flat_map { |package| package.fetch("targets") }
    targets.select { |target| target.fetch("kind") == ["test"] }.map { |target| target.fetch("name") }.uniq
  end

  # node_modules is missing or older than the lockfile.
  def stale?
    lock = File.join(ROOT, "ui/package-lock.json")
    installed = File.join(ROOT, "ui/node_modules/.package-lock.json")
    !File.exist?(installed) || File.mtime(lock) > File.mtime(installed)
  end

  def run(args)
    chosen = options(args)
    steps = steps(chosen, files: chosen[:part] ? test_files : [], ci: !ENV["CI"].nil?, stale: stale?,
                          helm: system("command -v helm >/dev/null"))
    failed = steps.reject do |name, command|
      puts "\n==> #{name}: #{command}"
      ok = system(command, chdir: ROOT)
      puts(ok ? "    ok" : "    FAILED")
      ok
    end
    abort "\nFailed: #{failed.map(&:first).join(', ')}" if failed.any?
    puts "\nAll #{'chosen ' if chosen[:part] || chosen[:without_server_tests]}checks passed."
  rescue OptionParser::ParseError => e
    abort "check.rb: #{e.message}"
  end
end

Check.run(ARGV) if $PROGRAM_NAME == __FILE__
