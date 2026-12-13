#!/usr/bin/env ruby
# SPDX-License-Identifier: MPL-2.0
# frozen_string_literal: true

# Builds OxiDocket brand assets from oxidocket-mark.svg.
#
#   ruby docs/brand/build.rb                      # PNG icons + favicon into ui/public
#   ruby docs/brand/build.rb --wordmark FONT      # also re-outline the wordmarks
#
# FONT is Bricolage Grotesque Bold as .ttf or WOFF 1.0 (the static
# @fontsource/bricolage-grotesque package ships latin-700-normal.woff).
# Needs rsvg-convert; --wordmark also needs hb-view (harfbuzz).

require "fileutils"
require "tmpdir"
require "zlib"

BRAND = __dir__
PUBLIC = File.expand_path("../../ui/public", __dir__)
ASSETS = File.expand_path("../../ui/src/assets", __dir__)
MARK = File.join(BRAND, "oxidocket-mark.svg")
FAVICON = File.join(BRAND, "oxidocket-favicon.svg") # small-size variant
CANVAS_DARK = "#0d1615"
TEXT = { "dark" => "#e3ede9", "light" => "#12201d" }.freeze # text colour for a dark / light background

def run(*cmd)
  system(*cmd, exception: true)
end

# The inner markup (defs + shapes) of the mark, for embedding.
def mark_body
  File.read(MARK)[%r{<defs>.*</svg>}m].sub(%r{</svg>\s*\z}, "")
end

# WOFF 1.0 -> sfnt. Each table is zlib-compressed independently.
def woff_to_sfnt(data)
  sig, flavor, _len, count = data.unpack("NNNn")
  return data unless sig == 0x774F4646

  tables = (0...count).map do |i|
    tag, off, comp, orig, csum = data[44 + (i * 20), 20].unpack("a4NNNN")
    raw = data[off, comp]
    [tag, comp == orig ? raw : Zlib::Inflate.inflate(raw), csum]
  end
  search = 2**Math.log2(count).floor
  out = [flavor, count, search * 16, Math.log2(search).to_i, (count - search) * 16].pack("Nnnnn")
  offset = 12 + (count * 16)
  body = +""
  tables.each do |tag, table, csum|
    out << [tag, csum, offset + body.bytesize, table.bytesize].pack("a4NNN")
    body << table << ("\0" * ((4 - (table.bytesize % 4)) % 4))
  end
  out + body
end

# Outline "OxiDocket" with harfbuzz and return [paths, advance width] at size 100.
def outline_text(font, text, tracking)
  Dir.mktmpdir do |dir|
    ttf = File.join(dir, "font.ttf")
    File.binwrite(ttf, woff_to_sfnt(File.binread(font)))
    svg = IO.popen(["hb-view", "--font-file=#{ttf}", "--font-size=100", "--margin=0", "--output-format=svg", text], &:read)
    glyphs = svg.scan(%r{<g id="(glyph-[\d-]+)">\s*<path d="([^"]*)"}m).to_h
    uses = svg.scan(/<use xlink:href="#(glyph-[\d-]+)" x="([\d.]+)" y="([\d.]+)"/)
    paths = uses.each_with_index.map do |(id, x, y), i|
      %(<path transform="translate(#{(x.to_f + (i * tracking)).round(2)} #{y})" d="#{glyphs.fetch(id).gsub(/\s+/, ' ').strip}"/>)
    end
    width = svg[/width="([\d.]+)"/, 1].to_f + ((uses.size - 1) * tracking)
    [paths, width]
  end
end

def build_wordmarks(font)
  paths, width = outline_text(font, "OxiDocket", -2.5)
  scale = 0.46
  text_x = 76
  total = (text_x + (width * scale)).ceil + 2
  TEXT.each do |bg, color|
    File.write(File.join(BRAND, "oxidocket-wordmark-on-#{bg}.svg"), <<~SVG)
      <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 #{total} 64" role="img" aria-labelledby="odk-title">
        <title id="odk-title">OxiDocket</title>
        #{mark_body.strip}
        <g fill="#{color}" transform="translate(#{text_x} 10.5) scale(#{scale})">
          #{paths.join("\n    ")}
        </g>
      </svg>
    SVG
  end
  puts "wordmarks: #{total}x64"
end

def build_icons
  FileUtils.mkdir_p(PUBLIC)
  FileUtils.cp(FAVICON, File.join(PUBLIC, "favicon.svg"))
  FileUtils.mkdir_p(ASSETS)
  FileUtils.cp(MARK, File.join(ASSETS, "oxidocket-mark.svg")) # imported by Logo.svelte
  [16, 32].each do |px|
    run("rsvg-convert", "-w", px.to_s, "-h", px.to_s, FAVICON, "-o", File.join(PUBLIC, "favicon-#{px}.png"))
  end
  # Home-screen icons get an opaque canvas with safe-zone padding (iOS fills
  # transparency with black; Android masks to a circle).
  { "apple-touch-icon.png" => [180, 0.72], "icon-192.png" => [192, 0.72], "icon-512.png" => [512, 0.72],
    "icon-maskable-512.png" => [512, 0.58] }.each do |name, (size, fill)|
    inner = (size * fill).round
    Dir.mktmpdir do |dir|
      mark = File.join(dir, "mark.png")
      run("rsvg-convert", "-w", inner.to_s, "-h", inner.to_s, MARK, "-o", mark)
      run("magick", "-size", "#{size}x#{size}", "xc:#{CANVAS_DARK}", mark, "-gravity", "center", "-composite",
          "-strip", File.join(PUBLIC, name))
    end
  end
  puts "icons written to #{PUBLIC}"
end

if (i = ARGV.index("--wordmark"))
  build_wordmarks(ARGV.fetch(i + 1) { abort "--wordmark needs a font path" })
end
build_icons
