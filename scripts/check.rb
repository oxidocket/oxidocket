#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# The quality gate. Every change must pass this before it is committed/merged.
#   ruby scripts/check.rb          # everything
#   ruby scripts/check.rb --fast   # skip UI build and age gate

ROOT = File.expand_path("..", __dir__)
fast = ARGV.include?("--fast")

steps = [
  ["spdx tests", "ruby scripts/spdx_test.rb"],
  ["age gate tests", "ruby scripts/age_gate_test.rb"],
  ["key hash tests", "ruby scripts/hash_api_key_test.rb"],
  ["build cleaning tests", "ruby scripts/clean_builds_test.rb"],
  ["spdx headers", "ruby scripts/spdx.rb"],
  ["yaml", "ruby scripts/yaml_check.rb"],
  ["rustfmt","cargo fmt --all --check"],
  ["clippy", "cargo clippy --all-targets --locked -- -D warnings"],
  ["rust tests", "cargo test --locked"],
]
unless fast
# Reinstall when node_modules is missing or older than the lockfile.
lock = File.join(ROOT, "ui/package-lock.json")
installed = File.join(ROOT, "ui/node_modules/.package-lock.json")
stale = !File.exist?(installed) || File.mtime(lock) > File.mtime(installed)
steps << ["ui install", "npm ci --prefix ui --no-audit --no-fund"] if stale
  steps << ["ui tests", "npm test --prefix ui -- --passWithNoTests"]
  steps << ["ui build", "npm run build --prefix ui"]
  steps << ["age gate", "ruby scripts/age_gate.rb"]
  # Locally, where helm is installed. CI runs it in its own job with the pinned
  # helm; the runner's preinstalled helm renders slightly differently.
  steps << ["chart", "ruby deploy/scripts/chart.rb check"] if !ENV["CI"] && system("command -v helm >/dev/null")
end

failed = steps.reject do |name, cmd|
  puts "\n==> #{name}: #{cmd}"
  ok = system(cmd, chdir: ROOT)
  puts(ok ? "    ok" : "    FAILED")
  ok
end

if failed.empty?
  puts "\nAll checks passed."
else
  puts "\nFailed: #{failed.map(&:first).join(', ')}"
  exit 1
end
