#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Tests for scripts/hash_api_key.rb.
#   ruby scripts/hash_api_key_test.rb

require "minitest/autorun"
require "open3"
require "pty"
require "rbconfig"
require "stringio"
require "timeout"
require_relative "hash_api_key"

class HashApiKeyTest < Minitest::Test
  SCRIPT = File.expand_path("hash_api_key.rb", __dir__)

  # The same pair is pinned in crates/oxidocket/src/auth/token.rs, so the two
  # implementations cannot drift apart.
  KEY = "odk_#{'A' * 43}"
  HASH = "21d600ad0d69ab9e4f668c2dcfc979147bc170d159e7729f6b6260b994cf0cd2"

  # Fails the test if anything reads from it.
  class Unreadable
    def method_missing(name, *) = raise("standard input was used: #{name}")
    def respond_to_missing?(*) = true
  end

  def run_script(*argv, stdin: "")
    stdin = StringIO.new(stdin) if stdin.is_a?(String)
    out = StringIO.new
    err = StringIO.new
    [HashApiKey.run(argv, stdin:, stdout: out, stderr: err), out.string, err.string]
  end

  def test_the_fixed_vector_matches_the_server
    assert_equal HASH, HashApiKey.digest(KEY)
  end

  def test_a_key_on_standard_input_gives_only_the_hash_on_standard_output
    ["", "\n", "\r\n"].each do |ending|
      status, out, = run_script(stdin: KEY + ending)
      assert_equal 0, status
      assert_equal "#{HASH}\n", out
    end
  end

  def test_a_bad_key_is_refused_without_repeating_it
    ["", "\n", "hunter2", "A" * 43, "ODK_#{'A' * 43}", "odk_#{'A' * 42}", "odk_#{'A' * 44}",
     "odk_#{'A' * 42}+", "odk_#{'A' * 42}/", "odk_#{'A' * 43}=", " #{KEY}", "#{KEY} ",
     "#{KEY}\n\n", "#{KEY}\n#{KEY}", "x\n#{KEY}", "odk_#{'A' * 42}\xFF", "é#{KEY}"].each do |bad|
      status, out, err = run_script(stdin: bad)
      assert_equal 1, status, bad.inspect
      assert_empty out
      assert_match(/SHA-256 is\s+only safe/, err)
      assert_match(/--generate/, err)
      refute_includes err.b, bad.b.strip unless bad.b.strip.empty?
    end
  end

  # 43 characters hold 258 bits. The two spare bits must be zero, or a strict
  # decoder (the server's) refuses the key.
  def test_a_key_with_stray_final_bits_is_refused
    status, out, = run_script(stdin: "odk_#{'A' * 42}B")
    assert_equal 1, status
    assert_empty out
  end

  def test_a_key_as_an_argument_is_refused_before_reading_anything
    [[KEY], ["--key=#{KEY}"], ["--generate", KEY], ["--help", KEY]].each do |argv|
      status, out, err = run_script(*argv, stdin: Unreadable.new)
      assert_equal 2, status, argv.inspect
      assert_empty out
      assert_match(/shell history/, err)
      refute_includes err, KEY
    end
  end

  def test_generate_puts_the_hash_on_standard_output_and_the_labeled_key_on_standard_error
    status, out, err = run_script("--generate", stdin: Unreadable.new)
    assert_equal 0, status
    key = err[/^ *(odk_\S+)$/, 1]
    assert HashApiKey.valid?(key)
    assert_equal "#{HashApiKey.digest(key)}\n", out
    assert_match(/SECRET.*password manager.*#{key}.*OXIDOCKET_ADMIN_API_KEY_HASH/m, err)
  end

  def test_generated_keys_are_valid_and_differ
    keys = Array.new(50) { HashApiKey.generate }
    assert(keys.all? { |k| HashApiKey.valid?(k) })
    assert_equal keys, keys.uniq
  end

  def test_help_goes_to_standard_output
    %w[-h --help].each do |flag|
      status, out, err = run_script(flag, stdin: Unreadable.new)
      assert_equal 0, status
      assert_match(/--generate.*OXIDOCKET_ADMIN_API_KEY_HASH.*Exit codes/m, out)
      assert_empty err
    end
  end

  def test_the_real_process_is_pipeable_and_sets_its_exit_code
    out, _err, status = Open3.capture3(RbConfig.ruby, SCRIPT, stdin_data: "#{KEY}\n")
    assert_equal ["#{HASH}\n", 0], [out, status.exitstatus]
    out, _err, status = Open3.capture3(RbConfig.ruby, SCRIPT, stdin_data: "nope\n")
    assert_equal ["", 1], [out, status.exitstatus]
  end

  def test_a_key_typed_at_a_terminal_is_not_echoed
    screen = at_terminal { |input| input.puts(KEY) }
    assert_includes screen, HASH
    refute_includes screen, KEY
    assert_equal 0, $?.exitstatus
  end

  def test_ctrl_c_and_ctrl_d_at_the_prompt_exit_without_a_backtrace
    { "\x03" => 130, "\x04" => 1 }.each do |char, code|
      screen = at_terminal { |input| input.write(char) }
      refute_match(/hash_api_key\.rb:\d+/, screen)
      assert_equal code, $?.exitstatus
    end
  end

  private

  # Runs the script on a pseudo-terminal, yields its input at the prompt and
  # returns everything the screen showed. Sets $?.
  def at_terminal
    screen = +""
    # A background job ignores Ctrl-C, and the script would inherit that.
    interrupt = trap("INT", "DEFAULT")
    Timeout.timeout(20) do
      PTY.spawn(RbConfig.ruby, SCRIPT) do |output, input, pid|
        screen << output.readpartial(1024) until screen.include?("not shown): ")
        yield input
        begin
          loop { screen << output.readpartial(1024) }
        rescue EOFError, Errno::EIO
          # The script has exited; Linux reports that as EIO.
        end
        Process.wait(pid)
      end
    end
    screen
  ensure
    trap("INT", interrupt || "DEFAULT")
  end
end
