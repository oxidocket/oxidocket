#!/usr/bin/env ruby
# frozen_string_literal: true

# Every source file carries `SPDX-License-Identifier: MPL-2.0` in a comment
# at (or as near as its format allows to) the top.
#   ruby scripts/spdx.rb         # list tracked files missing the header; exit 1 if any
#   ruby scripts/spdx.rb --fix   # add the header to them
#
# Migrations are exempt: sqlx checksums them and they are never edited once
# merged. Data files (JSON, CSV, SVG), docs and lockfiles are not source.

module Spdx
  ID = "SPDX-License-Identifier: MPL-2.0"
  # The header must appear within this many lines of the top.
  NEAR_TOP = 5
  EXEMPT = %r{\Acrates/[^/]+/migrations/}

  HASH = ->(id) { "# #{id}" }
  # [file name pattern, comment, line that must stay above the header]
  STYLES = [
    [/\.(rs|js)\z/, ->(id) { "// #{id}" }, nil],
    [/\.rb\z/, HASH, /\A#!/],
    # Helm templates (any extension): trimmed so the comment renders nothing
    # into manifests or install notes. Before YAML, which they also match.
    [%r{(\.tpl|/templates/[^/]+)\z}, ->(id) { "{{/* #{id} */ -}}" }, nil],
    [/\.(ya?ml|toml)\z/, HASH, nil],
    [%r{(\A|/)Containerfile\z}, HASH, nil],
    [/\.css\z/, ->(id) { "/* #{id} */" }, nil],
    [/\.svelte\z/, ->(id) { "<!-- #{id} -->" }, nil],
    [/\.html\z/, ->(id) { "<!-- #{id} -->" }, /\A<!doctype/i],
  ].freeze

  module_function

  def style(path)
    return nil if path.match?(EXEMPT)

    STYLES.find { |pattern, _, _| path.match?(pattern) }
  end

  def applies?(path) = !style(path).nil?

  def header?(text) = text.lines.first(NEAR_TOP).any? { |line| line.include?(ID) }

  # The text with the header added; unchanged when it already has one.
  def with_header(path, text)
    _, comment, keep_above = style(path) || raise(ArgumentError, "no header style for #{path}")
    return text if header?(text)

    lines = text.lines
    above = keep_above && lines.first&.match?(keep_above) ? [lines.shift] : []
    # A template comment trims the newline after it; elsewhere a blank line
    # separates the header from the file's own opening, unless it follows a
    # line (shebang, doctype) that must stay first.
    gap = above.empty? && !comment.call("").start_with?("{{") && lines.first != "\n" ? "\n" : ""
    [*above, "#{comment.call(ID)}\n", gap, *lines].join
  end

  def tracked_files(root)
    IO.popen(["git", "-C", root, "ls-files", "-z"], &:read).split("\0")
  end

  def run(root, fix:)
    missing = tracked_files(root).select do |path|
      file = File.join(root, path)
      applies?(path) && File.file?(file) && !header?(File.read(file))
    end
    if fix
      missing.each do |path|
        file = File.join(root, path)
        File.write(file, with_header(path, File.read(file)))
      end
      puts "Added the SPDX header to #{missing.size} file(s)."
      return true
    end
    return true.tap { puts "SPDX: every source file has the header." } if missing.empty?

    puts "Missing `#{ID}` (run `ruby scripts/spdx.rb --fix`):", missing.map { |p| "  #{p}" }
    false
  end
end

exit(Spdx.run(File.expand_path("..", __dir__), fix: ARGV.include?("--fix")) ? 0 : 1) if $PROGRAM_NAME == __FILE__
