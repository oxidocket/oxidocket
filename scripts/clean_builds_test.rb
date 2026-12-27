#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Tests for scripts/clean_builds.rb.
#   ruby scripts/clean_builds_test.rb

require "minitest/autorun"
require "fileutils"
require "stringio"
require "tmpdir"
require_relative "clean_builds"

class CleanBuildsTest < Minitest::Test
  DAY = 24 * 60 * 60

  def setup
    @root = File.realpath(Dir.mktmpdir)
    @live = build("aa/11111111111111")
    @left = build("bb/22222222222222")
  end

  def teardown = FileUtils.rm_rf(@root)

  # A build folder as Cargo lays it out, last used `days` ago.
  def build(name, package: "oxidocket", days: 30)
    dir = File.join(@root, name)
    FileUtils.mkdir_p(File.join(dir, "debug/build", package))
    File.write(File.join(dir, "CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55\n")
    File.write(File.join(dir, "debug/.cargo-build-lock"), "")
    age(dir, days)
    dir
  end

  def age(dir, days)
    past = Time.now - (days * DAY)
    Dir.glob("#{dir}/**/*", File::FNM_DOTMATCH).each { |f| File.utime(past, past, f) }
    File.utime(past, past, dir)
  end

  def run_script(*argv, owned: [@live])
    out = StringIO.new
    err = StringIO.new
    [CleanBuilds.run(argv, stdout: out, stderr: err, owned: -> { owned }), out.string, err.string]
  end

  def test_it_lists_what_no_checkout_uses_and_deletes_nothing
    status, out, = run_script
    assert_equal 0, status
    assert_includes out, @left
    refute_includes out, @live
    assert_path_exists @left
  end

  def test_it_deletes_only_when_told_to
    status, = run_script("--delete")
    assert_equal 0, status
    refute_path_exists @left
    refute_path_exists File.dirname(@left)
    assert_path_exists @live
  end

  def test_folders_of_other_projects_stay
    other = build("cc/33333333333333", package: "another")
    run_script("--delete")
    assert_path_exists other
  end

  def test_folders_used_lately_stay
    recent = build("cc/33333333333333", days: 2)
    _, out, = run_script("--delete")
    assert_path_exists recent
    refute_includes out, recent
    run_script("--delete", "--days", "1")
    refute_path_exists recent
  end

  # A new build touches the lock, not always the folder.
  def test_a_build_counts_as_use
    FileUtils.touch(File.join(@left, "debug/.cargo-build-lock"))
    run_script("--delete")
    assert_path_exists @left
  end

  def test_folders_that_cargo_did_not_name_stay
    mine = build("mine/22222222222222")
    plain = build("bb/notes")
    run_script("--delete")
    assert_path_exists mine
    assert_path_exists plain
  end

  def test_links_are_not_followed
    outside = build("elsewhere/44444444444444")
    FileUtils.mkdir_p(File.join(@root, "dd"))
    File.symlink(outside, File.join(@root, "dd/44444444444444"))
    run_script("--delete")
    assert_path_exists outside
  end

  # The setting may lead through a link, as in `~/drive/cargo-build`.
  def test_a_linked_base_is_the_same_folder
    link = "#{@root}-link"
    File.symlink(@root, link)
    run_script("--delete", owned: [@live.sub(@root, link)])
    assert_path_exists @live
    refute_path_exists @left
  ensure
    File.delete(link)
  end

  def test_a_base_with_two_names_is_looked_at_once
    link = "#{@root}-link"
    File.symlink(@root, link)
    # A worktree in which nobody has built yet has no folder to resolve.
    _, out, = run_script(owned: [@live, "#{link}/ee/55555555555555"])
    assert_includes out, "1 folders"
  ensure
    File.delete(link)
  end

  def test_builds_in_the_checkout_leave_nothing_behind
    status, out, = run_script("--delete", owned: ["/src/oxidocket/target"])
    assert_equal 0, status
    assert_includes out, "Nothing to clean"
    assert_path_exists @left
  end

  def test_nothing_is_deleted_if_a_checkout_cannot_be_asked
    out = StringIO.new
    err = StringIO.new
    asked = -> { raise CleanBuilds::Error, "cargo failed" }
    assert_equal 1, CleanBuilds.run(["--delete"], stdout: out, stderr: err, owned: asked)
    assert_includes err.string, "cargo failed"
    assert_path_exists @left
  end

  def test_wrong_arguments
    [["--all"], ["--days"], ["--days", "x"], ["--days", "-1"], ["extra"]].each do |argv|
      status, _, err = run_script(*argv)
      assert_equal 2, status, argv.inspect
      assert_includes err, "usage"
    end
    assert_path_exists @left
  end

  def test_it_finds_the_folder_of_this_checkout
    assert(CleanBuilds.owned.all? { |dir| dir.start_with?("/") })
  end
end
