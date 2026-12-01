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
//! Tiny, server-rendered, no scripts (the CSP allows none inline), styled
//! with the UI's dark-theme tokens (`ui/src/styles/tokens.css`).

use crate::sso::flow::COMPLETE_PATH;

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
<html lang="en" data-theme="dark">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Continue as {display_name}? · OxiDocket</title>
<style>
  :root {{ --bg: #0d1615; --surface: #131e1c; --border: #253532; --text: #e3ede9;
          --text-muted: #9bafa9; --accent-solid: #3fb889; --accent-solid-hover: #52c898;
          --on-accent: #04140d; --focus: #8ae6be; --radius-lg: 12px; --radius-sm: 6px; }}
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
  a {{ color: var(--text-muted); }}
  :focus-visible {{ outline: 2px solid var(--focus); outline-offset: 2px; }}
</style>
</head>
<body>
<main>
  <h1>Continue as {display_name}?</h1>
  <p>{provider} signed you in as <strong>{display_name}</strong> (<strong>{username}</strong>).
     If that is not you, cancel.</p>
  <form method="post" action="{COMPLETE_PATH}" class="actions">
    <input type="hidden" name="ticket" value="{ticket}">
    <input type="hidden" name="b" value="{tag}">
    <button type="submit" autofocus>Continue</button>
    <a href="/login">Cancel</a>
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
    }
}
