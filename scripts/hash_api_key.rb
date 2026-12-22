#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Hashes an OxiDocket API key, or generates one with its hash, for
# OXIDOCKET_ADMIN_API_KEY_HASH.
#
#   ruby scripts/hash_api_key.rb              # hash a key read from standard input
#   ruby scripts/hash_api_key.rb --generate   # make a new key and hash it
#   ruby scripts/hash_api_key.rb --help
#
# The hash must equal `auth::token::hash` in the server; the tests of both pin
# the same example.

require "digest"
require "io/console"
require "securerandom"

module HashApiKey
  PREFIX = "odk_"
  # 32 bytes as URL-safe base64 without padding.
  FORMAT = /\A#{PREFIX}([A-Za-z0-9_-]{43})\z/

  OK = 0
  BAD_KEY = 1
  BAD_USAGE = 2
  INTERRUPTED = 130

  HELP = <<~TEXT
    Usage:
      ruby scripts/hash_api_key.rb              Hash an existing API key
      ruby scripts/hash_api_key.rb --generate   Generate a new key and hash it
      ruby scripts/hash_api_key.rb --help       Show this help

    Set OXIDOCKET_ADMIN_API_KEY_HASH to the hash in the server's environment.
    Keep the key itself in a password manager; the server never needs it.

    An existing key is read from standard input: type it at the prompt (it is not
    shown), or pipe it from a password manager. Never put it on the command line.

    Standard output gets the hash and nothing else, so it can be piped. Everything
    else, including a generated key, goes to standard error.
    Do not discard standard error with --generate, or the new key is lost.

    Exit codes: 0 success, 1 not a valid key, 2 wrong usage, 130 interrupted.
  TEXT

  BAD_KEY_MESSAGE = <<~TEXT
    Not an OxiDocket API key. A key is "#{PREFIX}" and 43 URL-safe base64 characters
    (32 random bytes). Passwords and made-up keys are refused because SHA-256 is
    only safe for long random keys: anything shorter can be guessed from its hash.
    Make a key with: ruby scripts/hash_api_key.rb --generate
  TEXT

  BAD_USAGE_MESSAGE = <<~TEXT
    Unknown argument. This script does not accept a key on the command line.
    If you just entered a key there, it may now be in your shell history and was
    visible to other processes. Stop using that key and make a new one with:
      ruby scripts/hash_api_key.rb --generate
    See --help for usage.
  TEXT

  module_function

  def generate = PREFIX + SecureRandom.urlsafe_base64(32)

  # Lowercase hex SHA-256 of the whole key text, prefix included.
  def digest(key) = Digest::SHA256.hexdigest(key)

  def valid?(key)
    encoded = key.b[FORMAT, 1] or return false
    # Strict decoding also refuses stray bits in the last character.
    "#{encoded.tr('-_', '+/')}=".unpack1("m0").bytesize == 32
  rescue ArgumentError
    false
  end

  def run(argv, stdin: $stdin, stdout: $stdout, stderr: $stderr)
    case argv
    when [] then hash_existing(stdin, stdout, stderr)
    when ["--generate"] then generate_and_hash(stdout, stderr)
    when ["-h"], ["--help"]
      stdout.puts HELP
      OK
    else
      # The arguments may hold a key, so they are not repeated here.
      stderr.puts BAD_USAGE_MESSAGE
      BAD_USAGE
    end
  end

  def hash_existing(stdin, stdout, stderr)
    key = read_key(stdin, stderr)
    unless valid?(key)
      stderr.puts BAD_KEY_MESSAGE
      return BAD_KEY
    end
    stdout.puts digest(key)
    OK
  end

  def read_key(stdin, stderr)
    return stdin.read.b.chomp unless stdin.tty?

    # Prompt only once echo is off, so nothing typed at the prompt is shown.
    key = stdin.noecho do |io|
      stderr.print "API key (not shown): "
      io.gets
    end
    stderr.puts
    key.to_s.chomp
  end

  def generate_and_hash(stdout, stderr)
    key = generate
    stderr.puts <<~TEXT
      SECRET API key. It is shown only once: save it in a password manager now.

        #{key}

      Hash of that key. It is not the key: set it in the server's environment as
      OXIDOCKET_ADMIN_API_KEY_HASH.

    TEXT
    stdout.puts digest(key)
    OK
  end
end

if $PROGRAM_NAME == __FILE__
  begin
    exit HashApiKey.run(ARGV)
  rescue Interrupt
    $stderr.puts
    exit HashApiKey::INTERRUPTED
  end
end
