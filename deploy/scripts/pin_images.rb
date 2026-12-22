#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Re-pin the third-party base/bundled images to the current multi-arch index
# digest of their tag. Images are written as `docker.io/library/<name>:<tag>@sha256:<digest>`
# in the files listed in scripts/pinned_images.rb; this rewrites only the digest.
#
#   ruby deploy/scripts/pin_images.rb           # rewrite digests in place
#   ruby deploy/scripts/pin_images.rb --check   # report drift, exit 1 if any
#
# Review the diff and let CI build before merging: a new digest is new code.

require_relative "../../scripts/pinned_images"

ROOT = File.expand_path("../..", __dir__)

check = ARGV.include?("--check")
cache = {}
drift = 0

PinnedImages::FILES.each do |rel|
  path = File.join(ROOT, rel)

  text = File.read(path)
  updated = text.gsub(PinnedImages::PATTERN) do |ref|
    m = Regexp.last_match
    current = cache[[m[:name], m[:tag]]] ||= PinnedImages::Repository.new(m[:name]).index_digest(m[:tag])
    next ref if current == m[:digest]

    drift += 1
    puts "#{rel}: #{m[:name]}:#{m[:tag]} #{m[:digest][0, 19]}… -> #{current[0, 19]}…"
    PinnedImages::Ref.new(m[:name], m[:tag], current).to_s
  end
  File.write(path, updated) if !check && updated != text
end

puts(drift.zero? ? "All pinned images are current." : "#{drift} image reference(s) #{check ? 'are stale' : 'updated'}.")
exit 1 if check && drift.positive?
