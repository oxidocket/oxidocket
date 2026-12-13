#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Tests for scripts/age_gate.rb.
#   ruby scripts/age_gate_test.rb

require "minitest/autorun"
require "tmpdir"
require_relative "age_gate"

class AgeGateRegistryTest < Minitest::Test
  # A registry that serves canned documents and counts its fetches.
  class FakeRegistry < Registry
    attr_reader :fetches

    def initialize(path, docs)
      super(path)
      @docs = docs
      @fetches = 0
    end

    def fetch(url)
      @fetches += 1
      @docs.fetch(url)
    end
  end

  URL = "https://registry.npmjs.org/vite"

  def with_cache(doc)
    Dir.mktmpdir do |dir|
      path = File.join(dir, "cache.json")
      File.write(path, JSON.generate(URL => doc))
      yield path
    end
  end

  def test_a_cached_document_that_has_the_version_is_reused
    with_cache("time" => { "8.4.0" => "2026-11-26T10:59:36Z" }) do |path|
      reg = FakeRegistry.new(path, {})
      doc = reg.get_json(URL) { |d| d.dig("time", "8.4.0") }
      assert_equal "2026-11-26T10:59:36Z", doc.dig("time", "8.4.0")
      assert_equal 0, reg.fetches
    end
  end

  def test_a_version_published_after_the_cache_was_written_refetches
    with_cache("time" => { "8.4.0" => "2026-11-26T10:59:36Z" }) do |path|
      fresh = { "time" => { "8.4.0" => "2026-11-26T10:59:36Z", "8.4.1" => "2026-12-02T03:26:07Z" } }
      reg = FakeRegistry.new(path, URL => fresh)
      doc = reg.get_json(URL) { |d| d.dig("time", "8.4.1") }
      assert_equal "2026-12-02T03:26:07Z", doc.dig("time", "8.4.1")
      assert_equal 1, reg.fetches
    end
  end

  def test_the_refetched_document_is_saved
    with_cache("time" => {}) do |path|
      fresh = { "time" => { "1.0.0" => "2026-01-01T00:00:00Z" } }
      reg = FakeRegistry.new(path, URL => fresh)
      reg.get_json(URL) { |d| d.dig("time", "1.0.0") }
      reg.save
      assert_equal fresh, JSON.parse(File.read(path)).fetch(URL)
    end
  end
end
