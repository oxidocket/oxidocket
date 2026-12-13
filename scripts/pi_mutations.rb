#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Mutation testing of the free-text tokenisation (`crate::pi`): break one
# security-relevant line at a time, run the pi tests, and report which tests
# notice. A mutation that no test catches is a missing test.
#
#   ruby scripts/pi_mutations.rb            # all mutations
#   ruby scripts/pi_mutations.rb aad        # those whose name contains "aad"
#
# Needs DATABASE_URL (see scripts/test_db.rb). Each mutation is a replacement
# (a string, or a regexp where rustfmt may move whitespace) applied to a source
# file and restored afterwards, also if the script is interrupted. A pattern
# that no longer matches stops the script: it never reports a mutation it did
# not apply. It runs cargo itself and waits for it (no process polling).

ROOT = File.expand_path("..", __dir__)
SRC = "crates/oxidocket/src"
CARGO = "cargo test -p oxidocket --no-fail-fast"

# The fewest test binaries that can notice a mutation (building each costs minutes).
def tests_for(name)
  case name
  when /^(detector|alias)/ then "#{CARGO} --lib"
  when /^(aad|bidx|interpolation|neutralise|ownership: (not|values|existing))/ then "#{CARGO} --lib --test pi_store"
  else "#{CARGO} --lib --test pi_store --test pi_surfaces"
  end
end

Mutation = Struct.new(:name, :edits)

def edit(file, from, to) = [File.join(SRC, file), from, to]

# `admin_entry(&admin, <action>, ...)` on any number of lines.
def audit_call(action) = /admin_entry\(\s*&admin,\s*"#{action}",\s*"pi",\s*&kind,\s*json!\(\{[^}]*\}\),?\s*\)/m

def raw_entry(action, data)
  "crate::audit::Entry { actor_id: Some(admin.id), action: \"#{action}\", target_type: \"pi\", " \
    "target_id: kind.to_owned(), project_id: None, data: json!(#{data}) }"
end

MUTATIONS = [
  Mutation.new("aad: owner id not bound", [edit("pi/store.rs", "{table}:{owner_id}:{column}\")", "{table}:{column}\")")]),
  Mutation.new("aad: owner column not bound", [edit("pi/store.rs", "{table}:{owner_id}:{column}\")", "{table}:{owner_id}\")")]),
  Mutation.new("aad: owner table not bound", [edit("pi/store.rs", "{kind}:{table}:{owner_id}", "{kind}:{owner_id}")]),
  Mutation.new("aad: kind not bound", [edit("pi/store.rs", "pi_values.value:{id}:{kind}:", "pi_values.value:{id}:")]),
  Mutation.new("aad: value id not bound", [edit("pi/store.rs", "pi_values.value:{id}:{kind}:", "pi_values.value:{kind}:")]),
  Mutation.new("bidx: context shared with users.email", [edit("pi/detect.rs", "bidx_context: \"pi.email.bidx.v1\"", "bidx_context: \"users.email.bidx.v1\"")]),
  Mutation.new("bidx: address not normalised", [edit("pi/detect.rs", "normalise: normalise_email,", "normalise: |s| s.to_owned(),")]),
  Mutation.new("interpolation: owner not checked", [edit("pi/store.rs", ".filter(|s| s.is_owned_by(&owner))", ".filter(|_| true)")]),
  Mutation.new("neutralise: incoming reference characters kept", [edit("pi/reference.rs", "if text.contains(OPEN) {", "if false {")]),
  Mutation.new("erasure: open to any signed-in user", [
    edit("api/admin/pi.rs", /admin: AdminUser,(\s*JsonBody\(body\): JsonBody<PiEraseRequest>,\s*\) -> ApiResult<Json<PiErased>>)/, 'admin: crate::auth::AuthUser,\1'),
    edit("api/admin/pi.rs", audit_call("pi.erase"), raw_entry("pi.erase", '{ "kind": kind, "erased": erased }')),
  ]),
  Mutation.new("erasure: find open to any signed-in user", [
    edit("api/admin/pi.rs", /admin: AdminUser,(\s*JsonBody\(body\): JsonBody<PiRequest>,\s*\) -> ApiResult<Json<PiFound>>)/, 'admin: crate::auth::AuthUser,\1'),
    edit("api/admin/pi.rs", audit_call("pi.find"), raw_entry("pi.find", '{ "kind": kind, "found": count }')),
  ]),
  Mutation.new("erasure: audit records the value", [
    edit("api/admin/pi.rs", "\"include_aliases\": body.include_aliases,", "\"include_aliases\": body.include_aliases, \"email\": body.email,"),
  ]),
  Mutation.new("erasure: erase includes aliases without the flag", [
    edit("pi/admin.rs", "let (aliases, aliases_kept) = if include_aliases {", "let (aliases, aliases_kept) = if true || include_aliases {"),
  ]),
  Mutation.new("erasure: find reports an alias as exact", [
    edit("pi/admin.rs", "SELECT v.id, 'alias' FROM pi_value_aliases", "SELECT v.id, 'exact' FROM pi_value_aliases"),
  ]),
  Mutation.new("export: the values of every row are read", [
    edit("pi/store.rs", "let holds_one = if holds_one.is_empty() {", "let holds_one = if true {"),
  ]),
  Mutation.new("erasure: text containing an address accepted", [
    edit("pi/search.rs", ".filter(|f| found.is_empty() && f.range == (0..text.len()))?;", ".filter(|f| found.is_empty())?;"),
  ]),
  Mutation.new("detector: single-label domains accepted", [edit("pi/detect.rs", "(1..labels.len()).rev()", "(0..labels.len()).rev()")]),
  Mutation.new("detector: one-letter top-level domains accepted", [edit("pi/detect.rs", "letters.chars().count() >= 2", "letters.chars().count() >= 1")]),
  Mutation.new("detector: numeric top-level domains accepted", [edit("pi/detect.rs", ".find(|c: char| !is_letter_or_mark(c))", ".find(|c: char| !is_word(c))")]),
  Mutation.new("detector: local part limit 64 -> 65", [edit("pi/detect.rs", "const MAX_LOCAL: usize = 64;", "const MAX_LOCAL: usize = 65;")]),
  # (Keeping a trailing dot is an equivalent mutation: it is an empty label,
  # which ends the list of labels either way. No such mutation here.)
  Mutation.new("detector: leading punctuation kept", [edit("pi/detect.rs", /kept = kept\s*\.trim_start_matches\(.*?\);/m, "kept = &kept[..];")]),
  Mutation.new("detector: over-long local part skipped, not clamped", [
    edit("pi/detect.rs", "let excess = kept.chars().count().saturating_sub(MAX_LOCAL);\n        if excess > 0 {", "let excess = kept.chars().count().saturating_sub(MAX_LOCAL);\n        if excess > 0 {\n            return None;\n        }\n        if false {"),
  ]),
  Mutation.new("detector: combining marks not part of a name", [
    edit("pi/detect.rs", /GeneralCategoryGroup::Number\s*\|\s*GeneralCategoryGroup::Mark\s*\)/, "GeneralCategoryGroup::Number)"),
  ]),
  Mutation.new("detector: symbols and emoji count as part of a name", [
    edit("pi/detect.rs", /GeneralCategoryGroup::Number\s*\|\s*GeneralCategoryGroup::Mark\s*\)/, "GeneralCategoryGroup::Number | GeneralCategoryGroup::Mark | GeneralCategoryGroup::Symbol)"),
  ]),
  Mutation.new("detector: a keycap is part of a name", [
    edit("pi/detect.rs", /&& c\.general_category\(\) != GeneralCategory::EnclosingMark/, "&& true"),
  ]),
  Mutation.new("alias: a word in a script written with spaces counts as glued", [
    edit("pi/detect.rs", /\.all\(is_unspaced_script\)/, ".all(|c| !c.is_ascii())"),
  ]),
  Mutation.new("alias: a one-character tail counts", [
    edit("pi/detect.rs", "tail.chars().count() >= 2", "tail.chars().count() >= 1"),
  ]),
  Mutation.new("export: the guard ignores the description of an issue", [
    edit("portability/export.rs", /&\["summary",\s*"description"\]/, '&["summary"]'),
  ]),
  Mutation.new("export: the guard ignores the old value of a history row", [
    edit("portability/export.rs", /&\["old_value",\s*"new_value"\]/, '&["new_value"]'),
  ]),
  Mutation.new("detector: invisible characters hide an address", [edit("pi/detect.rs", "if !text.chars().any(is_ignorable) {", "if true {")]),
  Mutation.new("detector: invisible characters change the blind index", [
    edit("pi/detect.rs", "crate::users::email::normalize(&strip_ignorable(address))", "crate::users::email::normalize(address)"),
  ]),
  Mutation.new("alias: glued domain word not known as the address", [
    edit("pi/detect.rs", "domains.extend(glued_domain_head(domain));", "let _ = glued_domain_head(domain);"),
  ]),
  Mutation.new("alias: word in another script before the address not known", [
    edit("pi/detect.rs", "locals.extend(glued_local_tail(local));", "let _ = glued_local_tail(local);"),
  ]),
  Mutation.new("alias: a title-case domain is also known as a shorter one", [
    edit("pi/detect.rs", "(capitalised(label) && !capitalised(before))", "capitalised(label)"),
  ]),
  Mutation.new("alias: a long top-level word is not a glued word", [
    edit("pi/detect.rs", "label.len() >= 5 ||", "label.len() >= 50 ||"),
  ]),
  Mutation.new("ownership: values no longer used are not deleted", [
    edit("pi/store.rs", "AND NOT (id = ANY($4))\",", "AND id = ANY($4)\","),
  ]),
  Mutation.new("ownership: no lock around concurrent edits", [
    edit("pi/store.rs", "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))", "SELECT hashtextextended($1, 0)"),
  ]),
  Mutation.new("ownership: existing values not reused", [
    edit("pi/store.rs", "known.insert((kind, spelling), id);", "let _ = (kind, spelling, id);"),
  ]),
  Mutation.new("ownership: comment edit does not lock the comment first", [
    edit("work/comments.rs", "WHERE issue_id = $1 AND id = $2 FOR UPDATE\")", "WHERE issue_id = $1 AND id = $2\")"),
  ]),
  Mutation.new("ownership: filter edit does not lock the filter first", [
    edit("search/filters.rs", "SELECT 1 FROM saved_filters WHERE id = $1 FOR UPDATE", "SELECT 1 FROM saved_filters WHERE id = $1"),
  ]),
  Mutation.new("ownership: project edit does not lock the project first", [
    edit("work/projects.rs", "SELECT 1 FROM projects WHERE id = $1 FOR UPDATE", "SELECT 1 FROM projects WHERE id = $1"),
  ]),
  Mutation.new("ownership: every occurrence not counted", [
    edit("pi/store.rs", "prepared.iter().map(Prepared::occurrences).sum::<usize>() > MAX_VALUES", "values.len() > MAX_VALUES"),
  ]),
  Mutation.new("history: values not tokenised", [
    edit("work/history.rs", "Some(key) if pi::holds_values(&old) || pi::holds_values(&new) => {", "Some(key) if false && (pi::holds_values(&old) || pi::holds_values(&new)) => {"),
  ]),
  Mutation.new("search: address words fall back to ILIKE", [
    edit("search/oql/compile.rs", "if addresses.is_empty() {", "if true || addresses.is_empty() {"),
  ]),
  Mutation.new("search: the owner column is ignored", [
    edit("pi/search.rs", /AND v\.owner_column IN \(\{columns\}\)\{visible\}\n/, "AND true{visible}\n"),
  ]),
  Mutation.new("search: the alias side-table lookup removed", [
    edit("pi/search.rs", "WHERE a.value_id = v.id AND a.alias_bidx = {bidx}", "WHERE false AND a.value_id = v.id AND a.alias_bidx = {bidx}"),
  ]),
  Mutation.new("search: the hits are one set joined to the rows", [
    edit("pi/search.rs", /EXISTS \(SELECT 1 FROM pi_values v\s+WHERE v\.owner_table = '\{table\}' AND v\.owner_id = .*?alias_bidx = \{bidx\}\)\)\)"/m,
         %q{{id_expr} IN (SELECT CASE WHEN v.owner_table = '{table}' THEN v.owner_id::uuid END FROM pi_values v WHERE v.value_bidx = {bidx} AND v.owner_table = '{table}' AND v.owner_column IN ({columns}) UNION ALL SELECT CASE WHEN v.owner_table = '{table}' THEN v.owner_id::uuid END FROM pi_value_aliases a JOIN pi_values v ON v.id = a.value_id WHERE a.alias_bidx = {bidx} AND v.owner_table = '{table}' AND v.owner_column IN ({columns}))"}),
  ]),
  Mutation.new("quick search: the window's candidates are joined to a set of hits", [
    edit("search/quick.rs", "sql.address_by_row = true;", "sql.address_by_row = false;"),
  ]),
  Mutation.new("search: the set of hits is not limited to the visible projects", [
    edit("pi/search.rs", /format!\(" AND v\.project_id = ANY\(\{p\}\)"\)/, "String::new()"),
  ]),
  Mutation.new("search: the owner lookup cannot use its index", [
    edit("pi/search.rs", "v.owner_id = ({id_expr})::text", "(v.owner_id || '') = ({id_expr})::text"),
  ]),
  Mutation.new("search: summary cursor holds the stored text", [
    edit("search/oql/fields.rs", /"regexp_replace\(i\.summary,[^"]*"/, '"i.summary"'),
  ]),
  Mutation.new("filters: names compared by their stored text", [
    edit("search/filters.rs", "name_bidx: name_index(secret, &f.name),", "name_bidx: Uuid::now_v7().as_bytes().to_vec(),"),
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
    originals[file] ||= File.read(path)
    current = File.read(path)
    applies = from.is_a?(Regexp) ? current.match?(from) : current.include?(from)
    abort "cannot apply #{m.name}: #{from.inspect} not in #{file}" unless applies
    replaced = from.is_a?(Regexp) ? current.sub(from, to) : current.sub(from) { to }
    File.write(path, replaced) unless ENV["DRY"]
  end
  puts "\n=== #{m.name}"
  next puts("    (dry run: the patterns apply)") if ENV["DRY"]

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
