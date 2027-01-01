// SPDX-License-Identifier: MPL-2.0

//! The "Continue as …?" page shown before a SAML login completes.
//!
//! Why: a SAML login ends on our origin after a cross-site POST, and an
//! attacker who gets a victim to finish *the attacker's* login (for example
//! with a leaked AuthnRequest and a planted flow cookie) would otherwise
//! sign the victim in silently as the attacker. The page names the account
//! and needs a deliberate click, which submits a same-origin form: the
//! session is only created by that POST, which a cross-site page cannot make
//! with our `SameSite=Lax` cookies.
//!
//! Tiny, server-rendered, no scripts (its [`CSP`] allows none), styled
//! with the UI's dark-theme tokens (`ui/src/styles/tokens.css`).

use crate::sso::flow::COMPLETE_PATH;

const CANCEL_PATH: &str = "/api/v1/auth/sso/cancel";

/// The Content-Security-Policy of this page. It is stricter than that of the UI
/// (`app::CSP`): the page needs its own styles and its form, and nothing else.
pub const CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; \
frame-ancestors 'none'; base-uri 'none'";

/// The OxiDocket mark (`ui/src/assets/oxidocket-mark.svg`), inlined so the
/// page makes no extra requests. Copied rather than `include_str!`ed because
/// the container's Rust build stage does not see `ui/`; keep the two in sync.
const MARK: &str = r##"<svg class="mark" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" aria-hidden="true" focusable="false"><defs><linearGradient id="odk-patina" x1="0" y1="0" x2="1" y2="0.18"><stop offset="0" stop-color="#e0864a"/><stop offset="0.265" stop-color="#d0743d"/><stop offset="0.315" stop-color="#3db487"/><stop offset="1" stop-color="#228f67"/></linearGradient><mask id="odk-cut" maskUnits="userSpaceOnUse" x="0" y="0" width="64" height="64"><rect width="64" height="64" fill="#fff"/><g fill="#000"><circle cx="21" cy="20.5" r="1.6"/><circle cx="21" cy="26.2" r="1.6"/><circle cx="21" cy="31.9" r="1.6"/><circle cx="21" cy="37.6" r="1.6"/><circle cx="21" cy="43.3" r="1.6"/></g><path d="M28.5 32.5 35.5 39.5 49 24.5" fill="none" stroke="#000" stroke-width="5.6" stroke-linecap="round" stroke-linejoin="round"/></mask></defs><path transform="rotate(-8 32 32)" mask="url(#odk-cut)" fill="url(#odk-patina)" d="M12 14.5H52A6 6 0 0 1 58 20.5V27A5 5 0 0 0 58 37V43.5A6 6 0 0 1 52 49.5H12A6 6 0 0 1 6 43.5V37A5 5 0 0 0 6 27V20.5A6 6 0 0 1 12 14.5Z"/></svg>"##;

/// HTML-escape text for element content and quoted attribute values.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Render the confirmation page.
pub fn page(display_name: &str, username: &str, provider: &str, ticket: &str, tag: &str) -> String {
    let (display_name, username, provider) =
        (escape(display_name), escape(username), escape(provider));
    let (ticket, tag) = (escape(ticket), escape(tag));
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Continue as {display_name}? · OxiDocket</title>
<style>
  :root {{ color-scheme: dark; --bg: #0d1615; --surface: #131e1c; --border: #253532; --text: #e3ede9;
          --text-muted: #9bafa9; --accent-solid: #3fb889; --accent-solid-hover: #52c898;
          --on-accent: #04140d; --focus: #8ae6be; --radius-lg: 12px; --radius-sm: 6px; }}
  @media (prefers-color-scheme: light) {{
    :root {{ color-scheme: light; --bg: #eef3f1; --surface: #ffffff; --border: #d4dedb; --text: #12201d;
            --text-muted: #4b5d58; --accent-solid: #0f7d55; --accent-solid-hover: #0b6947;
            --on-accent: #ffffff; --focus: #0c7650; }}
  }}
  * {{ box-sizing: border-box; }}
  body {{ margin: 0; min-height: 100vh; display: grid; place-items: center; background: var(--bg);
          color: var(--text); font: 420 0.875rem/1.5 ui-sans-serif, system-ui, -apple-system, 'Segoe UI', sans-serif; }}
  main {{ width: min(380px, calc(100vw - 32px)); background: var(--surface); border: 1px solid var(--border);
          border-radius: var(--radius-lg); padding: 32px; }}
  h1 {{ font-size: 1.25rem; font-weight: 620; margin: 0 0 8px; }}
  p {{ color: var(--text-muted); margin: 0 0 24px; }}
  strong {{ color: var(--text); font-weight: 540; }}
  .actions {{ display: flex; gap: 12px; align-items: center; }}
  button {{ font: inherit; font-weight: 540; height: 34px; padding: 0 16px; border: 0; cursor: pointer;
            border-radius: var(--radius-sm); background: var(--accent-solid); color: var(--on-accent); }}
  button:hover {{ background: var(--accent-solid-hover); }}
  button.link {{ background: none; color: var(--text-muted); padding: 0 4px; text-decoration: underline;
                 font-weight: 420; }}
  button.link:hover {{ background: none; color: var(--text); }}
  .mark {{ display: block; width: 40px; height: 40px; margin: 0 0 16px; }}
  :focus-visible {{ outline: 2px solid var(--focus); outline-offset: 2px; }}
</style>
</head>
<body>
<main>
  {MARK}
  <h1>Continue as {display_name}?</h1>
  <p>{provider} signed you on as <strong>{display_name}</strong> (<strong>{username}</strong>).
     If that is not you, cancel.</p>
  <form method="post" action="{COMPLETE_PATH}" class="actions">
    <input type="hidden" name="ticket" value="{ticket}">
    <input type="hidden" name="b" value="{tag}">
    <button type="submit" autofocus>Continue</button>
    <button type="submit" class="link" formaction="{CANCEL_PATH}">Cancel</button>
  </form>
</main>
</body>
</html>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_everything_user_controlled() {
        let html = page(
            "<script>alert(1)</script>",
            "a\"b",
            "IdP & co",
            "t\"><x",
            "0123456789abcdef",
        );
        assert!(!html.contains("<script>alert"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("a&quot;b"));
        assert!(html.contains("IdP &amp; co"));
        assert!(html.contains(r#"value="t&quot;&gt;&lt;x""#));
        assert!(html.contains(r#"method="post" action="/api/v1/auth/sso/complete""#));
        // A no-referrer policy makes browsers send `Origin: null` on the form
        // POST, which the completion endpoint (rightly) refuses.
        assert!(!html.contains("no-referrer"));
        assert!(html.contains(r#"formaction="/api/v1/auth/sso/cancel""#));
        assert!(html.contains("prefers-color-scheme: light"));
        assert!(html.contains("<svg class=\"mark\""));
        assert_eq!(
            html.matches("http").count(),
            1,
            "only the SVG namespace: no external resources"
        );
        assert!(!html.contains("src=") && !html.contains("<link"));
    }
}
