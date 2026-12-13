#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Tests for scripts/spdx.rb.
#   ruby scripts/spdx_test.rb

require "minitest/autorun"
require_relative "spdx"

class SpdxTest < Minitest::Test
  ID = "SPDX-License-Identifier: MPL-2.0"

  def test_rust_gets_a_line_comment_and_a_blank_line
    assert_equal "// #{ID}\n\n//! Docs.\nfn main() {}\n",
                 Spdx.with_header("src/main.rs", "//! Docs.\nfn main() {}\n")
  end

  def test_javascript_gets_a_line_comment
    assert_equal "// #{ID}\n\nexport const a = 1;\n",
                 Spdx.with_header("ui/src/a.js", "export const a = 1;\n")
  end

  def test_ruby_header_goes_after_the_shebang
    assert_equal "#!/usr/bin/env ruby\n# #{ID}\n# frozen_string_literal: true\n",
                 Spdx.with_header("scripts/x.rb", "#!/usr/bin/env ruby\n# frozen_string_literal: true\n")
  end

  def test_svelte_gets_an_html_comment
    assert_equal "<!-- #{ID} -->\n\n<script>\n</script>\n",
                 Spdx.with_header("ui/src/A.svelte", "<script>\n</script>\n")
  end

  def test_html_header_goes_after_the_doctype
    assert_equal "<!doctype html>\n<!-- #{ID} -->\n<html></html>\n",
                 Spdx.with_header("ui/index.html", "<!doctype html>\n<html></html>\n")
  end

  def test_css_gets_a_block_comment
    assert_equal "/* #{ID} */\n\n:root {}\n", Spdx.with_header("ui/a.css", ":root {}\n")
  end

  def test_yaml_toml_and_containerfile_get_hash_comments
    %w[a.yaml a.yml Cargo.toml deploy/Containerfile].each do |path|
      assert_equal "# #{ID}\n\nkey: 1\n", Spdx.with_header(path, "key: 1\n"), path
    end
  end

  def test_helm_templates_get_a_template_comment_that_renders_nothing
    assert_equal "{{/* #{ID} */ -}}\nOxiDocket\n",
                 Spdx.with_header("chart/templates/NOTES.txt", "OxiDocket\n")
    assert_equal "{{/* #{ID} */ -}}\n{{- define \"x\" -}}\n",
                 Spdx.with_header("chart/templates/_helpers.tpl", "{{- define \"x\" -}}\n")
  end

  def test_helm_yaml_templates_get_a_template_comment_not_a_yaml_comment
    assert_equal "{{/* #{ID} */ -}}\n{{- if .Values.x }}\n",
                 Spdx.with_header("chart/templates/pdb.yaml", "{{- if .Values.x }}\n")
  end

  def test_no_extra_blank_line_when_the_file_already_starts_with_one
    assert_equal "// #{ID}\n\nfn main() {}\n", Spdx.with_header("a.rs", "\nfn main() {}\n")
  end

  def test_files_with_a_header_are_left_alone
    text = "// #{ID}\n\nfn main() {}\n"
    assert_equal text, Spdx.with_header("a.rs", text)
    assert Spdx.header?(text)
  end

  def test_a_header_only_counts_near_the_top
    refute Spdx.header?("#{"x\n" * 10}// #{ID}\n")
  end

  def test_which_files_need_a_header
    %w[a.rs ui/a.js ui/A.svelte s.rb a.css ui/index.html a.yaml a.yml Cargo.toml
       deploy/Containerfile chart/templates/_helpers.tpl chart/templates/NOTES.txt].each do |path|
      assert Spdx.applies?(path), path
    end
    %w[a.json README.md logo.svg x.csv Cargo.lock LICENSE .gitignore notes.txt
       crates/oxidocket/migrations/0001_foundation.sql].each do |path|
      refute Spdx.applies?(path), path
    end
  end
end
