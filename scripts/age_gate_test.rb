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

class PinnedImagesTest < Minitest::Test
  # Serves canned registry documents.
  class FakeRepository < PinnedImages::Repository
    def initialize(docs, name = "example")
      super(name)
      @docs = docs
    end

    def json(path) = @docs.fetch(path)
  end

  # An index whose platforms have an SBOM with the given date, or none (nil).
  def image(dates)
    docs = {}
    entries = dates.flat_map do |arch, created|
      layers = created ? [{ "annotations" => { "in-toto.io/predicate-type" => "https://spdx.dev/Document" }, "digest" => "sbom-#{arch}" }] : []
      docs["manifests/att-#{arch}"] = { "layers" => layers }
      docs["blobs/sbom-#{arch}"] = { "predicate" => { "creationInfo" => { "created" => created } } }
      [{ "digest" => "img-#{arch}", "platform" => { "architecture" => arch } },
       { "digest" => "att-#{arch}", "platform" => { "architecture" => "unknown" },
         "annotations" => { "vnd.docker.reference.digest" => "img-#{arch}" } }]
    end
    docs["manifests/index"] = { "manifests" => entries }
    FakeRepository.new(docs)
  end

  def test_the_later_of_our_platforms_decides
    repo = image("amd64" => "2026-12-01T00:00:00Z", "arm64" => "2026-12-09T10:00:00Z", "s390x" => "2026-12-20T00:00:00Z")
    assert_equal Time.utc(2026, 12, 9, 10), repo.built_at("index")
  end

  def test_an_image_without_a_known_date_is_refused
    error = assert_raises(RuntimeError) { image("amd64" => "2026-12-01T00:00:00Z", "arm64" => nil).built_at("index") }
    assert_match(/no SBOM for arm64/, error.message)
    error = assert_raises(RuntimeError) { image("amd64" => "2026-12-01T00:00:00Z").built_at("index") }
    assert_match(/no arm64 image/, error.message)
  end

  # Only for images that are listed: for others a missing SBOM is an error.
  def test_an_image_listed_without_an_sbom_counts_from_its_own_date
    docs = { "manifests/index" => { "manifests" => %w[amd64 arm64].map { |a| { "digest" => a, "platform" => { "architecture" => a } } } } }
    { "amd64" => "2026-12-17T18:18:05Z", "arm64" => "2026-12-17T18:19:00Z" }.each do |arch, created|
      docs["manifests/#{arch}"] = { "config" => { "digest" => "cfg-#{arch}" } }
      docs["blobs/cfg-#{arch}"] = { "created" => created }
    end
    assert_equal Time.utc(2026, 12, 17, 18, 19), FakeRepository.new(docs, "gotenberg/gotenberg").built_at("index")
    assert_raises(RuntimeError) { FakeRepository.new(docs, "other/image").built_at("index") }
  end

  def test_every_listed_file_has_a_pin
    PinnedImages::FILES.each do |file|
      assert_match PinnedImages::PATTERN, File.read(File.join(ROOT, file)), file
    end
  end

  # A pin in a file that is not listed would escape the age gate.
  def test_every_file_with_a_pin_is_listed
    found = IO.popen(["git", "-C", ROOT, "grep", "-lE", "docker\\.io/[^ ]+@sha256:[0-9a-f]{64}"], &:readlines)
    assert_equal PinnedImages::FILES.sort, found.map(&:chomp).sort
  end
end

class AgeGateImagesTest < Minitest::Test
  REF = PinnedImages::Ref.new("example", "1", "sha256:#{'a' * 64}")

  def registry(dir, built)
    path = File.join(dir, "cache.json")
    File.write(path, JSON.generate(REF.to_s => built.utc.iso8601))
    Registry.new(path)
  end

  def test_only_an_image_younger_than_the_cutoff_is_reported
    Dir.mktmpdir do |dir|
      assert_empty check_images(registry(dir, CUTOFF - 60), [REF])
      found = check_images(registry(dir, CUTOFF + 60), [REF])
      assert_equal [["image", REF.to_s]], found.map { |v| [v.ecosystem, v.name] }
    end
  end
end
