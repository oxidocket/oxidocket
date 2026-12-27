#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Finds build folders that deleted worktrees left behind. With
# `build.build-dir = "…/{workspace-path-hash}"` in ~/.cargo/config.toml each
# worktree has a folder of its own there, tens of GB, which stays when the
# worktree goes. Cargo does not clean them up.
#
#   ruby scripts/clean_builds.rb            # list them; deletes nothing
#   ruby scripts/clean_builds.rb --delete   # delete them
#   ruby scripts/clean_builds.rb --days 1   # also those last used 1 day ago (default: 7)
#
# Only folders in which OxiDocket was built count, and only those that no
# worktree of this repository uses. A second clone is not known here: its folder
# is listed once nobody has built in it for that long.

require "fileutils"
require "json"
require "open3"
require "optparse"

module CleanBuilds
  ROOT = File.expand_path("..", __dir__)
  PACKAGE = "oxidocket"
  # What Cargo makes of `{workspace-path-hash}`.
  HASHED = %r{/\h{2}/\h{14}\z}
  DAY = 24 * 60 * 60

  class Error < StandardError; end

  module_function

  # The build folders of all worktrees that exist. Raises if one cannot tell:
  # then nobody knows what is left over.
  def owned
    list = capture("git", "-C", ROOT, "worktree", "list", "--porcelain")
    trees = list.scan(/^worktree (.+)$/).flatten
    trees.select { |tree| File.exist?(File.join(tree, "Cargo.toml")) }.map do |tree|
      meta = capture("cargo", "metadata", "--no-deps", "--offline", "--format-version", "1", chdir: tree)
      JSON.parse(meta)["build_directory"] or raise Error, "this Cargo does not tell its build folder"
    end
  end

  def capture(*command, **options)
    # A folder set for this shell only is not where the others build.
    out, err, status = Open3.capture3({ "CARGO_BUILD_BUILD_DIR" => nil }, *command, **options)
    status.success? ? out : raise(Error, "#{command.first(2).join(' ')}: #{err.strip}")
  end

  def leftovers(owned, days)
    owned = owned.map { |dir| File.exist?(dir) ? File.realpath(dir) : dir }
    bases = owned.grep(HASHED).map { |dir| File.dirname(dir, 2) }.select { |base| File.directory?(base) }
    bases.map { |base| File.realpath(base) }.uniq.flat_map do |base|
      Dir.glob("#{base}/*/*").select do |dir|
        dir.match?(HASHED) && File.realpath(dir) == dir && !owned.include?(dir) &&
          ours?(dir) && last_used(dir) < Time.now - (days * DAY)
      end
    end
  end

  def ours?(dir)
    File.exist?("#{dir}/CACHEDIR.TAG") &&
      Dir.glob("#{dir}/{*,*/*}/{build/#{PACKAGE},incremental/#{PACKAGE}-*}").any?
  end

  def last_used(dir)
    inside = Dir.glob("#{dir}/{*,*/*}/{.cargo-build-lock,.cargo-lock,build,incremental}")
    [dir, *inside].map { |path| File.mtime(path) }.max
  end

  def size(dir)
    out, = Open3.capture2("du", "-sk", dir)
    out.to_i / 1024.0 / 1024
  end

  def run(argv, stdout: $stdout, stderr: $stderr, owned: method(:owned))
    delete = false
    days = 7
    parser = OptionParser.new("usage: ruby scripts/clean_builds.rb [--delete] [--days N]") do |o|
      o.on("--delete") { delete = true }
      o.on("--days N", /\A\d+\z/) { |n| days = n.to_i }
    end
    raise OptionParser::NeedlessArgument, argv.first unless parser.parse(argv).empty?

    found = leftovers(owned.call, days)
    return stdout.puts("Nothing to clean.") || 0 if found.empty?

    total = found.sum do |dir|
      size(dir).tap do |gb|
        stdout.puts format("%7.1f GB  last used %s  %s", gb, last_used(dir).strftime("%Y-%m-%d"), dir)
        remove(dir) if delete
      end
    end
    stdout.puts format("%d folders, %.1f GB %s", found.size, total, delete ? "deleted." : "(--delete deletes them)")
    0
  rescue OptionParser::ParseError => e
    stderr.puts "#{e.message}\n#{parser.banner}"
    2
  rescue Error => e
    stderr.puts "Nothing deleted: #{e.message}"
    1
  end

  def remove(dir)
    FileUtils.rm_r(dir, secure: true)
    Dir.rmdir(File.dirname(dir)) if Dir.empty?(File.dirname(dir))
  end
end

exit CleanBuilds.run(ARGV) if $PROGRAM_NAME == __FILE__
