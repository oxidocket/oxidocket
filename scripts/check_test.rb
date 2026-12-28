#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Tests for scripts/check.rb.
#   ruby scripts/check_test.rb

require "minitest/autorun"
require "open3"
require_relative "check"

class CheckTest < Minitest::Test
  FILES = %w[admin agile issues pages spaces].freeze
  LOCAL = { helm: true, ci: false, stale: true }.freeze

  def names(args, **on) = Check.steps(Check.options(args), files: FILES, **LOCAL, **on).map(&:first)

  def server_tests(part, files = FILES) = Check.server_tests(part, files)

  def test_without_options_every_step_runs_and_cargo_chooses_the_tests
    assert_includes names([]), "ui build"
    assert_equal ["cargo test --locked"], server_tests(nil)
  end

  def test_the_parts_run_every_step_once
    parts = [["--server-tests", "1/2"], ["--server-tests", "2/2"], ["--without-server-tests"]]
    steps = parts.flat_map { |args| Check.steps(Check.options(args), files: FILES, **LOCAL) }
    assert_equal steps.uniq, steps
    assert_equal names([]).sort, steps.map(&:first).uniq.sort
  end

  def test_the_parts_run_every_server_test_once
    (1..7).each do |of|
      commands = (1..of).flat_map { |n| server_tests([n, of]) }
      assert_equal FILES, commands.join(" ").scan(/--test (\S+)/).flatten.sort, "#{of} parts"
      %w[--lib --bins --examples --doc].each do |kind|
        assert_equal 1, commands.join(" ").split.count(kind), "#{kind} in #{of} parts"
      end
    end
  end

  # `cargo test` without a target would run all of them.
  def test_a_part_without_files_runs_nothing
    assert_empty server_tests([2, 2], %w[admin])
  end

  def test_the_order_of_the_files_does_not_matter
    assert_equal server_tests([1, 2]), server_tests([1, 2], FILES.reverse)
  end

  def test_ci_leaves_the_age_gate_and_the_chart_to_their_own_jobs
    assert_equal ["age gate", "chart"], names([]) - names([], ci: true)
  end

  def test_fast_skips_the_interface_the_age_gate_and_the_chart
    assert_equal ["ui install", "ui tests", "ui build", "age gate", "chart"], names([]) - names(["--fast"])
  end

  def test_it_finds_the_test_files_that_cargo_knows
    here = Dir[File.join(Check::ROOT, "crates/*/tests/*.rs")].map { |f| File.basename(f, ".rs") }
    assert_equal here.sort, Check.test_files.sort
  end

  # A mistake must not pass as a run in which nothing failed.
  def test_it_refuses_wrong_options
    [%w[--server-tests 3/2], %w[--server-tests 0/2], %w[--server-tests 1], %w[--server-tests],
     %w[--server-tests 1/2 --without-server-tests], %w[--quick], %w[all]].each do |args|
      out, status = Open3.capture2e("ruby", File.join(__dir__, "check.rb"), *args)
      refute status.success?, args.join(" ")
      refute_includes out, "==>", args.join(" ")
    end
  end

  def test_the_parts_in_the_workflow_are_complete
    workflow = File.read(File.join(Check::ROOT, ".github/workflows/ci.yml"))
    parts = workflow.scan(%r{--server-tests (\d+)/(\d+)}).map { |part| part.map(&:to_i) }
    of = parts.map(&:last).uniq
    assert_equal 1, of.size
    assert_equal (1..of.first).to_a, parts.map(&:first).sort
    assert_equal 1, workflow.scan("--without-server-tests").size
  end
end
