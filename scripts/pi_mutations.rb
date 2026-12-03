#!/usr/bin/env ruby
# frozen_string_literal: true

# Mutation testing of the free-text tokenisation (`crate::pi`): break one
# security-relevant line at a time, run the pi tests, and report which tests
# notice. A mutation that no test catches is a missing test.
#
#   ruby scripts/pi_mutations.rb            # all mutations
#   ruby scripts/pi_mutations.rb aad        # those whose name contains "aad"
#
# Needs DATABASE_URL (see scripts/test_db.rb). Each mutation is a plain string
# replacement applied to a source file and restored afterwards (also if the
# script is interrupted). It runs cargo itself and waits for it: there is no
# process polling.

ROOT = File.expand_path("..", __dir__)
SRC = "crates/oxidocket/src"
CARGO = "cargo test -p oxidocket --no-fail-fast"

# The fewest test binaries that can notice a mutation (building each costs minutes).
def tests_for(name)
  case name
  when /^detector/ then "#{CARGO} --lib"
  when /^(aad|bidx|interpolation|neutralise|ownership)/ then "#{CARGO} --lib --test pi_store"
  else "#{CARGO} --lib --test pi_store --test pi_surfaces"
  end
end

Mutation = Struct.new(:name, :edits)

def edit(file, from, to) = [File.join(SRC, file), from, to]

MUTATIONS = [
  Mutation.new("aad: owner id not bound", [edit("pi/store.rs", "{table}:{owner_id}:{column}\")", "{table}:{column}\")")]),
  Mutation.new("aad: owner column not bound", [edit("pi/store.rs", "{table}:{owner_id}:{column}\")", "{table}:{owner_id}\")")]),
  Mutation.new("aad: owner table not bound", [edit("pi/store.rs", "{kind}:{table}:{owner_id}", "{kind}:{owner_id}")]),
  Mutation.new("aad: kind not bound", [edit("pi/store.rs", "pi_values.value:{id}:{kind}:", "pi_values.value:{id}:")]),
  Mutation.new("aad: value id not bound", [edit("pi/store.rs", "pi_values.value:{id}:{kind}:", "pi_values.value:{kind}:")]),
  Mutation.new("bidx: context shared with users.email", [edit("pi/detect.rs", "bidx_context: \"pi.email.bidx.v1\"", "bidx_context: \"users.email.bidx.v1\"")]),
  Mutation.new("bidx: address not normalised", [edit("pi/detect.rs", "normalise: crate::users::email::normalize,", "normalise: |s| s.to_owned(),")]),
  Mutation.new("interpolation: owner not checked", [edit("pi/store.rs", ".filter(|s| s.is_owned_by(&owner))", ".filter(|_| true)")]),
  Mutation.new("neutralise: incoming reference characters kept", [edit("pi/reference.rs", "if text.contains(OPEN) {", "if false {")]),
  Mutation.new("erasure: open to any signed-in user", [
    edit("api/admin/pi.rs", "    admin: AdminUser,\n    JsonBody(body): JsonBody<PiRequest>,\n) -> ApiResult<Json<PiErased>> {",
         "    admin: crate::auth::AuthUser,\n    JsonBody(body): JsonBody<PiRequest>,\n) -> ApiResult<Json<PiErased>> {"),
    edit("api/admin/pi.rs", "        admin_entry(\n            &admin,\n            \"pi.erase\",\n            \"pi\",\n            &kind,\n            json!({ \"kind\": kind, \"erased\": erased }),\n        ),",
         "        crate::audit::Entry {\n            actor_id: Some(admin.id),\n            action: \"pi.erase\",\n            target_type: \"pi\",\n            target_id: kind.to_owned(),\n            project_id: None,\n            data: json!({ \"kind\": kind, \"erased\": erased }),\n        },"),
  ]),
  Mutation.new("erasure: find open to any signed-in user", [
    edit("api/admin/pi.rs", "    admin: AdminUser,\n    JsonBody(body): JsonBody<PiRequest>,\n) -> ApiResult<Json<PiFound>> {", "    admin: crate::auth::AuthUser,\n    JsonBody(body): JsonBody<PiRequest>,\n) -> ApiResult<Json<PiFound>> {"),
    edit("api/admin/pi.rs", "admin_entry(&admin, \"pi.find\", \"pi\", &kind, json!({ \"kind\": kind, \"found\": count }))", "crate::audit::Entry { actor_id: Some(admin.id), action: \"pi.find\", target_type: \"pi\", target_id: kind.to_owned(), project_id: None, data: json!({ \"kind\": kind, \"found\": count }) }"),
  ]),
  Mutation.new("erasure: audit records the value", [
    edit("api/admin/pi.rs", "json!({ \"kind\": kind, \"erased\": erased })", "json!({ \"kind\": kind, \"erased\": erased, \"email\": body.email })"),
  ]),
  Mutation.new("detector: single-label domains accepted", [edit("pi/detect.rs", "labels.len() >= 2", "labels.len() >= 1")]),
  Mutation.new("detector: one-letter top-level domains accepted", [edit("pi/detect.rs", "tld.chars().count() >= 2 &&", "tld.chars().count() >= 1 &&")]),
  Mutation.new("detector: numeric top-level domains accepted", [edit("pi/detect.rs", "tld.chars().all(char::is_alphabetic)", "tld.chars().all(char::is_alphanumeric)")]),
  Mutation.new("detector: local part limit 64 -> 65", [edit("pi/detect.rs", "const MAX_LOCAL: usize = 64;", "const MAX_LOCAL: usize = 65;")]),
  Mutation.new("detector: trailing dot kept", [edit("pi/detect.rs", "trim_end_matches(['.', '-'])", "trim_end_matches(['-'])")]),
  Mutation.new("detector: leading punctuation kept", [edit("pi/detect.rs", "let trimmed = text[start..at].trim_start_matches(|c: char| !(c.is_alphanumeric() || c == '_'));", "let trimmed = &text[start..at];")]),
  Mutation.new("ownership: values no longer used are not deleted", [
    edit("pi/store.rs", "                AND NOT (id = ANY($4))\",", "                AND id = ANY($4)\","),
  ]),
  Mutation.new("ownership: no lock around concurrent edits", [
    edit("pi/store.rs", "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))", "SELECT hashtextextended($1, 0)"),
  ]),
  Mutation.new("ownership: existing values not reused", [
    edit("pi/store.rs", "known.insert((kind, spelling), id);", "let _ = (kind, spelling, id);"),
  ]),
  Mutation.new("history: values not tokenised", [
    edit("work/history.rs", "Some(key) if pi::holds_values(&old) || pi::holds_values(&new) => {", "Some(key) if false && (pi::holds_values(&old) || pi::holds_values(&new)) => {"),
  ]),
  Mutation.new("search: address words fall back to ILIKE", [
    edit("search/oql/compile.rs", "if addresses.is_empty() {", "if true || addresses.is_empty() {"),
  ]),
  Mutation.new("redaction: job errors stored as they are", [
    edit("coord/jobs.rs", "let described = crate::pi::redact(&format!(\"{err:#}\"));", "let described = format!(\"{err:#}\");"),
  ]),
  Mutation.new("labels: addresses accepted", [
    edit("work/issues.rs", "if !pi::detect::find_all(l).is_empty() {", "if false && !pi::detect::find_all(l).is_empty() {"),
  ]),
].freeze

filter = ARGV.first
selected = MUTATIONS.select { |m| filter.nil? || m.name.include?(filter) }
originals = {}

restore = lambda do
  originals.each { |path, text| File.write(File.join(ROOT, path), text) }
  originals.clear
end
at_exit(&restore)
%w[INT TERM].each { |s| trap(s) { restore.call; exit 130 } }

results = []
selected.each do |m|
  m.edits.each do |file, from, to|
    path = File.join(ROOT, file)
    text = originals[file] ||= File.read(path)
    current = File.read(path)
    abort "cannot apply #{m.name}: #{from.inspect} not in #{file}" unless current.include?(from)
    File.write(path, current.sub(from) { to })
    text # keep the original
  end
  puts "\n=== #{m.name}"
  output = IO.popen(tests_for(m.name), chdir: ROOT, err: %i[child out], &:read)
  restore.call
  failed = output.scan(/^test (\S+) \.\.\. FAILED$/).flatten.uniq.sort
  compile_error = output.include?("could not compile")
  verdict = compile_error ? "DOES NOT COMPILE" : (failed.empty? ? "SURVIVED" : "caught by #{failed.size}")
  puts "    #{verdict}: #{failed.first(6).join(', ')}#{failed.size > 6 ? ', ...' : ''}"
  results << [m.name, verdict, failed]
end

puts "\n| mutation | result | tests that fail |", "|---|---|---|"
results.each { |name, verdict, failed| puts "| #{name} | #{verdict} | #{failed.first(4).join(', ')}#{failed.size > 4 ? ', ...' : ''} |" }
exit(results.any? { |_, v, _| v == "SURVIVED" || v == "DOES NOT COMPILE" } ? 1 : 0)
