#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Every tracked YAML file must parse as strict YAML. Docker Compose accepts
# some invalid YAML that Dependabot and other tools reject.
#   ruby scripts/yaml_check.rb
#
# Helm templates are Go templates, not YAML, so they are skipped.

require "yaml"

ROOT = File.expand_path("..", __dir__)

files = IO.popen(["git", "-C", ROOT, "ls-files", "-z", "--", "*.yml", "*.yaml"], &:read)
          .split("\0").reject { |f| f.include?("/templates/") }
bad = files.filter_map do |f|
  YAML.load_stream(File.read(File.join(ROOT, f)))
  nil
rescue Psych::Exception => e
  "#{f}: #{e.message}"
end

if bad.empty?
  puts "YAML: all #{files.size} files parse."
else
  puts "Invalid YAML:", bad.map { |b| "  #{b}" }
  exit 1
end
