# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# The third-party images this repository pins by digest, and the Docker Hub
# requests about them. Used by deploy/scripts/pin_images.rb and scripts/age_gate.rb.

require "json"
require "net/http"
require "time"
require "uri"

module PinnedImages
  FILES = %w[
    deploy/Containerfile
    deploy/compose.yaml
    deploy/helm/oxidocket/values.yaml
    .github/workflows/ci.yml
    scripts/test_db.rb
  ].freeze
  PATTERN = %r{docker\.io/(?<name>[a-z0-9._-]+/[a-z0-9._-]+):(?<tag>[A-Za-z0-9._-]+)@(?<digest>sha256:[0-9a-f]{64})}

  Ref = Struct.new(:name, :tag, :digest) do
    def to_s = "docker.io/#{name}:#{tag}@#{digest}"
  end

  def self.refs(root)
    FILES.flat_map { |file| File.read(File.join(root, file)).scan(PATTERN) }.uniq.map { |parts| Ref.new(*parts) }
  end

  # Images whose build attaches no SBOM. The date in the image itself counts for
  # them. Before adding one, check that it is the time of the build, not a
  # rounded or fixed one.
  WITHOUT_SBOM = %w[gotenberg/gotenberg].freeze

  # One image on Docker Hub, e.g. `library/postgres`.
  class Repository
    TYPES = %w[
      application/vnd.oci.image.index.v1+json
      application/vnd.docker.distribution.manifest.list.v2+json
      application/vnd.oci.image.manifest.v1+json
      application/vnd.docker.distribution.manifest.v2+json
    ].join(", ")
    PLATFORMS = %w[amd64 arm64].freeze
    SBOM = "https://spdx.dev/Document"

    def initialize(name)
      @name = name
    end

    # The multi-arch index digest a tag points to now.
    def index_digest(tag)
      request("manifests/#{tag}", Net::HTTP::Head)["docker-content-digest"] or raise "#{@name}:#{tag}: no digest header"
    end

    # When an image was built, the later of the platforms we run on. The registry
    # does not tell when a digest was published; official images are published
    # soon after the build. The date comes from the SBOM that the build attaches,
    # because the date in the image itself can be rounded down (Debian).
    # Docker Hub counts every manifest request (100 an hour without an account),
    # so this makes only three for an image. Whoever builds the image writes both
    # dates: this keeps us from being the first users of a bad release, not from
    # one that lies about its age.
    def built_at(digest)
      entries = json("manifests/#{digest}").fetch("manifests")
      PLATFORMS.map do |arch|
        image = entries.find { |m| m.dig("platform", "architecture") == arch } or raise "#{@name}@#{digest}: no #{arch} image"
        next config_date(image) if WITHOUT_SBOM.include?(@name)

        sbom_date(entries, image) or raise "#{@name}@#{digest}: no SBOM for #{arch}, so its build date is not known"
      end.max
    end

    def json(path) = JSON.parse(request(path).body)

    private

    def sbom_date(entries, image)
      attestation = entries.find { |m| m.dig("annotations", "vnd.docker.reference.digest") == image["digest"] } or return
      layers = json("manifests/#{attestation['digest']}").fetch("layers")
      sbom = layers.find { |layer| layer.dig("annotations", "in-toto.io/predicate-type") == SBOM } or return
      Time.parse(json("blobs/#{sbom['digest']}").dig("predicate", "creationInfo", "created"))
    end

    def config_date(image)
      config = json("manifests/#{image['digest']}").dig("config", "digest")
      Time.parse(json("blobs/#{config}").fetch("created"))
    end

    def request(path, method = Net::HTTP::Get)
      headers = { "Authorization" => "Bearer #{token}", "Accept" => TYPES }
      res = send_request(URI("https://registry-1.docker.io/v2/#{@name}/#{path}"), headers, method)
      # Blobs are served from another host, which must not get the token.
      res = send_request(URI(res["location"]), {}, method) if res.is_a?(Net::HTTPRedirection)
      raise "#{@name} #{path}: HTTP #{res.code}" unless res.is_a?(Net::HTTPSuccess)

      res
    end

    def token
      @token ||= begin
        scope = "repository:#{@name}:pull"
        res = send_request(URI("https://auth.docker.io/token?service=registry.docker.io&scope=#{scope}"), {}, Net::HTTP::Get)
        raise "#{@name}: no registry token: HTTP #{res.code}" unless res.is_a?(Net::HTTPSuccess)

        JSON.parse(res.body).fetch("token")
      end
    end

    def send_request(uri, headers, method)
      Net::HTTP.start(uri.host, uri.port, use_ssl: true, open_timeout: 15, read_timeout: 30) do |http|
        http.request(method.new(uri, headers))
      end
    end
  end
end
