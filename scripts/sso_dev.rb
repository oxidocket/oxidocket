#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Local identity providers for SSO development and live tests (podman):
# OpenLDAP (plain, StartTLS and LDAPS) and Keycloak (OIDC + SAML).
#
#   ruby scripts/sso_dev.rb up          # start + configure both IdPs
#   ruby scripts/sso_dev.rb serve       # print the env to run OxiDocket for this setup
#   ruby scripts/sso_dev.rb token       # mint an admin API token (dev DB, via psql)
#   ruby scripts/sso_dev.rb configure   # create/update the providers in OxiDocket
#   ruby scripts/sso_dev.rb env         # print env vars for the live tests
#   ruby scripts/sso_dev.rb status
#   ruby scripts/sso_dev.rb down        # remove the containers
#
# `configure` talks to a running OxiDocket (default http://localhost:8104)
# and needs an admin token: OXIDOCKET_URL, OXIDOCKET_ADMIN_TOKEN.
#
# Overrides (for parallel setups): SSO_DEV_PREFIX (container names),
# SSO_DEV_LDAP_PORT, SSO_DEV_LDAPS_PORT, SSO_DEV_KC_PORT, SSO_DEV_DIR,
# OXIDOCKET_URL, OXIDOCKET_DATABASE_URL.
#
# Keycloak is published as http://127.0.0.1:18180 while OxiDocket runs on
# http://localhost:8104, so browser tests really cross sites (different
# hosts) and exercise SameSite cookie behaviour.
#
# Test accounts (password = "<name>-pw"):
#   LDAP:     alice (groups oxi-admins, staff), bob (staff)
#   Keycloak: carol (group oxi-admins), dave; alice (oxi-admins, same
#             e-mail as the LDAP alice: shows the e-mail conflict refusal)

require "json"
require "net/http"
require "openssl"
require "fileutils"
require "uri"

ROOT = File.expand_path("..", __dir__)
DIR = ENV.fetch("SSO_DEV_DIR", File.join(ROOT, "target", "sso-dev"))
PREFIX = ENV.fetch("SSO_DEV_PREFIX", "oxidocket-sso")
LDAP_NAME = "#{PREFIX}-ldap"
KC_NAME = "#{PREFIX}-keycloak"
LDAP_IMAGE = "docker.io/bitnamilegacy/openldap:2.6"
KC_IMAGE = "quay.io/keycloak/keycloak:26.4"
LDAP_PORT = Integer(ENV.fetch("SSO_DEV_LDAP_PORT", "11389"))
LDAPS_PORT = Integer(ENV.fetch("SSO_DEV_LDAPS_PORT", "11636"))
KC_PORT = Integer(ENV.fetch("SSO_DEV_KC_PORT", "18180"))
KC_URL = "http://127.0.0.1:#{KC_PORT}"
REALM = "oxidocket"
OIDC_CLIENT = "oxidocket"
OIDC_SECRET = "oxidocket-dev-oidc-secret"
SAML_ENTITY = "oxidocket-dev-saml"
LDAP_BASE = "dc=example,dc=org"
LDAP_ADMIN_PW = "ldap-admin-pw"
APP_URL = ENV.fetch("OXIDOCKET_URL", "http://localhost:8104")

def sh(*cmd, allow_fail: false, **opts)
  ok = system(*cmd, **opts)
  abort("command failed: #{cmd.join(' ')}") unless ok || allow_fail
  ok
end

def wait_for(what, timeout: 180)
  deadline = Time.now + timeout
  until yield
    abort("timed out waiting for #{what}") if Time.now > deadline
    sleep 2
  end
  puts "  #{what}: ready"
end

# ---------------------------------------------------------------- TLS ----

def write_certs
  FileUtils.mkdir_p(File.join(DIR, "certs"))
  ca_path = File.join(DIR, "certs", "ca.crt")
  return if File.exist?(ca_path)

  ca_key = OpenSSL::PKey::RSA.new(2048)
  ca = OpenSSL::X509::Certificate.new
  ca.version = 2
  ca.serial = 1
  ca.subject = ca.issuer = OpenSSL::X509::Name.parse("/CN=OxiDocket SSO dev CA")
  ca.public_key = ca_key.public_key
  ca.not_before = Time.now - 60
  ca.not_after = Time.now + (365 * 86_400)
  ef = OpenSSL::X509::ExtensionFactory.new(ca, ca)
  ca.add_extension(ef.create_extension("basicConstraints", "CA:TRUE", true))
  ca.add_extension(ef.create_extension("keyUsage", "keyCertSign,cRLSign", true))
  ca.sign(ca_key, OpenSSL::Digest.new("SHA256"))

  key = OpenSSL::PKey::RSA.new(2048)
  cert = OpenSSL::X509::Certificate.new
  cert.version = 2
  cert.serial = 2
  cert.subject = OpenSSL::X509::Name.parse("/CN=localhost")
  cert.issuer = ca.subject
  cert.public_key = key.public_key
  cert.not_before = ca.not_before
  cert.not_after = ca.not_after
  ef = OpenSSL::X509::ExtensionFactory.new(cert, ca)
  cert.add_extension(ef.create_extension("subjectAltName", "DNS:localhost,IP:127.0.0.1", false))
  cert.add_extension(ef.create_extension("extendedKeyUsage", "serverAuth", false))
  cert.sign(ca_key, OpenSSL::Digest.new("SHA256"))

  File.write(ca_path, ca.to_pem)
  File.write(File.join(DIR, "certs", "server.crt"), cert.to_pem)
  File.write(File.join(DIR, "certs", "server.key"), key.to_pem)
  # The container runs as an unprivileged user; dev-only key.
  FileUtils.chmod(0o644, File.join(DIR, "certs", "server.key"))
end

# --------------------------------------------------------------- LDAP ----

LDIF = <<~LDIF
  dn: #{LDAP_BASE}
  objectClass: dcObject
  objectClass: organization
  dc: example
  o: Example

  dn: ou=people,#{LDAP_BASE}
  objectClass: organizationalUnit
  ou: people

  dn: ou=groups,#{LDAP_BASE}
  objectClass: organizationalUnit
  ou: groups

  dn: uid=alice,ou=people,#{LDAP_BASE}
  objectClass: inetOrgPerson
  uid: alice
  cn: Alice Liddell
  sn: Liddell
  mail: alice@example.org
  userPassword: alice-pw

  dn: uid=bob,ou=people,#{LDAP_BASE}
  objectClass: inetOrgPerson
  uid: bob
  cn: Bob Builder
  sn: Builder
  mail: bob@example.org
  userPassword: bob-pw

  dn: cn=oxi-admins,ou=groups,#{LDAP_BASE}
  objectClass: groupOfNames
  cn: oxi-admins
  member: uid=alice,ou=people,#{LDAP_BASE}

  dn: cn=staff,ou=groups,#{LDAP_BASE}
  objectClass: groupOfNames
  cn: staff
  member: uid=alice,ou=people,#{LDAP_BASE}
  member: uid=bob,ou=people,#{LDAP_BASE}
LDIF

def ldap_up
  FileUtils.mkdir_p(File.join(DIR, "ldifs"))
  File.write(File.join(DIR, "ldifs", "10-tree.ldif"), LDIF)
  sh("podman", "rm", "-f", LDAP_NAME, out: File::NULL, err: File::NULL, allow_fail: true)
  sh("podman", "run", "-d", "--name", LDAP_NAME,
     "-p", "127.0.0.1:#{LDAP_PORT}:1389", "-p", "127.0.0.1:#{LDAPS_PORT}:1636",
     "-v", "#{File.join(DIR, 'ldifs')}:/ldifs:ro",
     "-v", "#{File.join(DIR, 'certs')}:/certs:ro",
     "-e", "LDAP_ROOT=#{LDAP_BASE}",
     "-e", "LDAP_ADMIN_USERNAME=admin",
     "-e", "LDAP_ADMIN_PASSWORD=#{LDAP_ADMIN_PW}",
     "-e", "LDAP_ALLOW_ANON_BINDING=no",
     "-e", "LDAP_ENABLE_TLS=yes",
     "-e", "LDAP_TLS_CERT_FILE=/certs/server.crt",
     "-e", "LDAP_TLS_KEY_FILE=/certs/server.key",
     "-e", "LDAP_TLS_CA_FILE=/certs/ca.crt",
     LDAP_IMAGE, out: File::NULL)
  wait_for("OpenLDAP") do
    system("podman", "exec", LDAP_NAME, "ldapsearch", "-x", "-H", "ldap://localhost:1389",
           "-D", "cn=admin,#{LDAP_BASE}", "-w", LDAP_ADMIN_PW, "-b", "ou=people,#{LDAP_BASE}",
           "(uid=alice)", "dn", out: File::NULL, err: File::NULL)
  end
end

# ----------------------------------------------------------- Keycloak ----

def http(method, url, body: nil, token: nil, form: nil)
  uri = URI(url)
  req = Net::HTTP.const_get(method.capitalize).new(uri)
  req["Authorization"] = "Bearer #{token}" if token
  if form
    req.set_form_data(form)
  elsif body
    req["Content-Type"] = "application/json"
    req.body = JSON.generate(body)
  end
  Net::HTTP.start(uri.host, uri.port, use_ssl: uri.scheme == "https", read_timeout: 30) { |h| h.request(req) }
end

def kc_token
  res = http(:post, "#{KC_URL}/realms/master/protocol/openid-connect/token",
             form: { grant_type: "password", client_id: "admin-cli", username: "admin", password: "admin" })
  abort("Keycloak admin login failed: #{res.code}") unless res.is_a?(Net::HTTPSuccess)
  JSON.parse(res.body)["access_token"]
end

def kc(method, path, body = nil, token:)
  res = http(method, "#{KC_URL}/admin/realms#{path}", body: body, token: token)
  abort("Keycloak #{method} #{path}: #{res.code} #{res.body}") unless res.is_a?(Net::HTTPSuccess)
  res.body.to_s.empty? ? nil : JSON.parse(res.body)
end

def keycloak_up
  sh("podman", "rm", "-f", KC_NAME, out: File::NULL, err: File::NULL, allow_fail: true)
  sh("podman", "run", "-d", "--name", KC_NAME, "-p", "127.0.0.1:#{KC_PORT}:8080",
     "-e", "KC_BOOTSTRAP_ADMIN_USERNAME=admin", "-e", "KC_BOOTSTRAP_ADMIN_PASSWORD=admin",
     "-e", "KC_HOSTNAME=#{KC_URL}",
     KC_IMAGE, "start-dev", out: File::NULL)
  wait_for("Keycloak") do
    http(:get, "#{KC_URL}/realms/master/.well-known/openid-configuration").is_a?(Net::HTTPSuccess)
  rescue StandardError
    false
  end
  configure_keycloak
end

def group_mapper(protocol)
  if protocol == "saml"
    { name: "groups", protocol: "saml", protocolMapper: "saml-group-membership-mapper",
      config: { "attribute.name" => "groups", "full.path" => "false", "single" => "false" } }
  else
    { name: "groups", protocol: "openid-connect", protocolMapper: "oidc-group-membership-mapper",
      config: { "claim.name" => "groups", "full.path" => "false", "id.token.claim" => "true",
                "access.token.claim" => "false", "userinfo.token.claim" => "true" } }
  end
end

def saml_property(name)
  { name: name, protocol: "saml", protocolMapper: "saml-user-property-mapper",
    config: { "user.attribute" => name, "attribute.name" => name,
              "attribute.nameformat" => "Basic" } }
end

# alice also exists in LDAP with the same e-mail: signing in through a second
# provider demonstrates the e-mail conflict refusal. carol and dave are
# Keycloak-only.
KC_USERS = {
  "alice" => ["Alice", "Liddell", "example.org", true],
  "carol" => ["Carol", "Danvers", "example.net", true],
  "dave" => ["Dave", "Lister", "example.net", false]
}.freeze

def keycloak_users(token, only: KC_USERS.keys)
  group_id = kc(:get, "/#{REALM}/groups?search=oxi-admins", token: token).first["id"]
  KC_USERS.slice(*only).each do |u, (first, last, domain, admin)|
    kc(:post, "/#{REALM}/users", {
         username: u, enabled: true, email: "#{u}@#{domain}", emailVerified: true,
         firstName: first, lastName: last,
         credentials: [{ type: "password", value: "#{u}-pw", temporary: false }]
       }, token: token)
    next unless admin

    id = kc(:get, "/#{REALM}/users?username=#{u}&exact=true", token: token).first["id"]
    kc(:put, "/#{REALM}/users/#{id}/groups/#{group_id}", token: token)
  end
end

def configure_keycloak
  t = kc_token
  kc(:post, "", { realm: REALM, enabled: true, sslRequired: "none" }, token: t)
  kc(:post, "/#{REALM}/groups", { name: "oxi-admins" }, token: t)
  keycloak_users(t)
  kc(:post, "/#{REALM}/clients", {
       clientId: OIDC_CLIENT, protocol: "openid-connect", enabled: true, publicClient: false,
       secret: OIDC_SECRET, standardFlowEnabled: true, directAccessGrantsEnabled: false,
       redirectUris: ["#{APP_URL}/api/v1/auth/oidc/*"], webOrigins: [],
       attributes: { "pkce.code.challenge.method" => "S256" },
       protocolMappers: [group_mapper("oidc")]
     }, token: t)
  kc(:post, "/#{REALM}/clients", {
       clientId: SAML_ENTITY, protocol: "saml", enabled: true, frontchannelLogout: false,
       redirectUris: ["#{APP_URL}/api/v1/auth/saml/*"],
       attributes: {
         "saml.server.signature" => "true", "saml.assertion.signature" => "true",
         "saml.signature.algorithm" => "RSA_SHA256", "saml.client.signature" => "false",
         "saml.authnstatement" => "true", "saml_name_id_format" => "username",
         "saml.force.name.id.format" => "true"
       },
       protocolMappers: [group_mapper("saml"), saml_property("email"),
                         saml_property("firstName"), saml_property("lastName")]
     }, token: t)
  puts "  Keycloak realm '#{REALM}': clients #{OIDC_CLIENT} (OIDC) and #{SAML_ENTITY} (SAML)"
end

def keycloak_saml_cert
  xml = http(:get, "#{KC_URL}/realms/#{REALM}/protocol/saml/descriptor").body
  b64 = xml[%r{<(?:ds:)?X509Certificate>([^<]+)</(?:ds:)?X509Certificate>}, 1] or abort("no IdP certificate")
  "-----BEGIN CERTIFICATE-----\n#{b64.gsub(/\s+/, '').scan(/.{1,64}/).join("\n")}\n-----END CERTIFICATE-----\n"
end

# ---------------------------------------------------- OxiDocket config ----

def provider_bodies
  ca = File.read(File.join(DIR, "certs", "ca.crt"))
  ldap_common = {
    user_base_dn: "ou=people,#{LDAP_BASE}", bind_dn: "cn=admin,#{LDAP_BASE}",
    group_base_dn: "ou=groups,#{LDAP_BASE}", ca_certificate: ca,
    mapping: { admin_groups: ["oxi-admins"] }
  }
  [
    { kind: "ldap", name: "Dev LDAP (StartTLS)", position: 10, enabled: true,
      config: ldap_common.merge(url: "ldap://localhost:#{LDAP_PORT}", starttls: true),
      secrets: { bind_password: LDAP_ADMIN_PW } },
    { kind: "ldap", name: "Dev LDAP (LDAPS)", position: 11, enabled: false,
      config: ldap_common.merge(url: "ldaps://localhost:#{LDAPS_PORT}"),
      secrets: { bind_password: LDAP_ADMIN_PW } },
    { kind: "oidc", name: "Keycloak (OIDC)", position: 20, enabled: true,
      config: { issuer_url: "#{KC_URL}/realms/#{REALM}", client_id: OIDC_CLIENT,
                mapping: { groups: "groups", admin_groups: ["oxi-admins"] } },
      secrets: { client_secret: OIDC_SECRET } },
    { kind: "saml", name: "Keycloak (SAML)", position: 30, enabled: true,
      config: { idp_entity_id: "#{KC_URL}/realms/#{REALM}",
                idp_sso_url: "#{KC_URL}/realms/#{REALM}/protocol/saml",
                idp_certificate: keycloak_saml_cert, sp_entity_id: SAML_ENTITY,
                mapping: { email: "email", display_name: "firstName", groups: "groups",
                           admin_groups: ["oxi-admins"] } } }
  ]
end

def configure_oxidocket
  token = ENV["OXIDOCKET_ADMIN_TOKEN"] or abort("set OXIDOCKET_ADMIN_TOKEN (an admin API token)")
  base = "#{APP_URL}/api/v1/admin/auth-providers"
  res = http(:get, base, token: token)
  abort("list providers: #{res.code} #{res.body}") unless res.code == "200"
  existing = JSON.parse(res.body).to_h { |p| [p["name"], p["id"]] }
  # Idempotent: update providers that already exist (e.g. after `down`/`up`
  # regenerated Keycloak's SAML signing key), create the others.
  provider_bodies.each do |body|
    res = if (id = existing[body[:name]])
            http(:patch, "#{base}/#{id}", body: body.except(:kind), token: token)
          else
            http(:post, base, body: body, token: token)
          end
    abort("#{body[:name]}: #{res.code} #{res.body}") unless %w[200 201].include?(res.code)
    p = JSON.parse(res.body)
    puts "  #{p['kind'].ljust(4)} #{p['id']}  #{p['name']}"
  end
end

DEV_DB = ENV.fetch("OXIDOCKET_DATABASE_URL", "postgres://oxidocket:oxidocket@localhost/oxidocket_sso")

def print_serve
  FileUtils.mkdir_p(DIR)
  key_file = File.join(DIR, "secret.key")
  File.write(key_file, [Random.urandom(32)].pack("m0")) unless File.exist?(key_file)
  puts <<~SH
    # createdb -h localhost -U oxidocket oxidocket_sso   (once)
    export OXIDOCKET_DATABASE_URL=#{DEV_DB}
    export OXIDOCKET_LISTEN=127.0.0.1:#{URI(APP_URL).port}
    export OXIDOCKET_PUBLIC_URL=#{APP_URL}
    export OXIDOCKET_SECRET_KEY=$(cat #{key_file})
    export OXIDOCKET_BOOTSTRAP_ADMIN_PASSWORD='change-me-please-123'
    export OXIDOCKET_LOG_FORMAT=pretty
    cargo run -- serve
  SH
end

# Dev only: there is no token endpoint on this branch yet, so insert a
# personal access token for the bootstrap admin directly (hash-only, as the
# server stores it).
def mint_token
  db = DEV_DB
  raw = "odk_#{[Random.urandom(32)].pack('m0').tr('+/', '-_').delete('=')}"
  hash = OpenSSL::Digest::SHA256.hexdigest(raw)
  sql = "INSERT INTO api_tokens (id, user_id, name, token_hash, token_prefix) " \
        "SELECT gen_random_uuid(), id, 'sso-dev', decode('#{hash}', 'hex'), '#{raw[0, 8]}' " \
        "FROM users WHERE username = 'admin'"
  out = IO.popen(["psql", "-qAt", db, "-c", sql], err: %i[child out], &:read)
  abort("psql failed: #{out}") unless $?.success?
  puts raw
end

def print_env
  puts <<~ENV
    export SSO_LDAP_URL=ldap://localhost:#{LDAP_PORT}
    export SSO_LDAPS_URL=ldaps://localhost:#{LDAPS_PORT}
    export SSO_LDAP_CA=#{File.join(DIR, 'certs', 'ca.crt')}
    export SSO_LDAP_BIND_PASSWORD=#{LDAP_ADMIN_PW}
    export SSO_OIDC_ISSUER=#{KC_URL}/realms/#{REALM}
  ENV
end

case ARGV.first
when "up"
  write_certs
  ldap_up
  keycloak_up
  puts "\nUp. Next: start OxiDocket on #{APP_URL}, then `ruby scripts/sso_dev.rb configure`."
when "configure" then configure_oxidocket
when "env" then print_env
when "serve" then print_serve
when "token" then mint_token
when "status" then sh("podman", "ps", "-a", "--filter", "name=#{PREFIX}")
when "down"
  [LDAP_NAME, KC_NAME].each { |n| sh("podman", "rm", "-f", n, allow_fail: true) }
else
  puts File.read(__FILE__)[/\A.*?\n\n(.*?)\n\nrequire/m, 1]
  exit 1
end
