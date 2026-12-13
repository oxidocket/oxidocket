#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Re-pin the third-party base/bundled images to the current multi-arch index
# digest of their tag. Images are written as `docker.io/library/<name>:<tag>@sha256:<digest>`
# in the files below; this rewrites only the digest.
#
#   ruby deploy/scripts/pin_images.rb           # rewrite digests in place
#   ruby deploy/scripts/pin_images.rb --check   # report drift, exit 1 if any
#
# Review the diff and let CI build before merging: a new digest is new code.

require "json"
require "net/http"
require "uri"

ROOT = File.expand_path("../..", __dir__)
FILES = %w[
  deploy/Containerfile
  deploy/compose.yaml
  deploy/helm/oxidocket/values.yaml
  .github/workflows/ci.yml
].freeze
PINNED = %r{docker\.io/library/(?<name>[a-z0-9._-]+):(?<tag>[A-Za-z0-9._-]+)@(?<digest>sha256:[0-9a-f]{64})}
INDEX_TYPES = %w[
  application/vnd.oci.image.index.v1+json
  application/vnd.docker.distribution.manifest.list.v2+json
].join(", ")

def http_get(url, headers = {}, method: Net::HTTP::Get)
  uri = URI(url)
  Net::HTTP.start(uri.host, uri.port, use_ssl: true, open_timeout: 15, read_timeout: 30) do |http|
    req = method.new(uri)
    headers.each { |k, v| req[k] = v }
    http.request(req)
  end
end

def index_digest(name, tag)
  scope = "repository:library/#{name}:pull"
  token = JSON.parse(http_get("https://auth.docker.io/token?service=registry.docker.io&scope=#{scope}").body)["token"]
  res = http_get("https://registry-1.docker.io/v2/library/#{name}/manifests/#{tag}",
                 { "Authorization" => "Bearer #{token}", "Accept" => INDEX_TYPES }, method: Net::HTTP::Head)
  raise "#{name}:#{tag}: HTTP #{res.code}" unless res.is_a?(Net::HTTPSuccess)

  res["docker-content-digest"] or raise "#{name}:#{tag}: no digest header"
end

check = ARGV.include?("--check")
cache = {}
drift = 0

FILES.each do |rel|
  path = File.join(ROOT, rel)
  next unless File.exist?(path)

  text = File.read(path)
  updated = text.gsub(PINNED) do |ref|
    m = Regexp.last_match
    current = cache[[m[:name], m[:tag]]] ||= index_digest(m[:name], m[:tag])
    next ref if current == m[:digest]

    drift += 1
    puts "#{rel}: #{m[:name]}:#{m[:tag]} #{m[:digest][0, 19]}… -> #{current[0, 19]}…"
    "docker.io/library/#{m[:name]}:#{m[:tag]}@#{current}"
  end
  File.write(path, updated) if !check && updated != text
end

puts(drift.zero? ? "All pinned images are current." : "#{drift} image reference(s) #{check ? 'are stale' : 'updated'}.")
exit 1 if check && drift.positive?
